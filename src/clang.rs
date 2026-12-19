#![allow(non_upper_case_globals)]

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_uint, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Arc;

use clang_sys::*;

pub type Library = Arc<SharedLibrary>;

pub fn load() -> Result<Library, String> {
    if let Some(lib) = clang_sys::get_library() {
        return Ok(lib);
    }
    // A release zip carries libclang next to the executable; prefer it to
    // whatever the system has, unless the user pointed somewhere else.
    if std::env::var_os("LIBCLANG_PATH").is_none() {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        if let Some(dir) = dir {
            let name = if cfg!(windows) {
                "libclang.dll"
            } else if cfg!(target_os = "macos") {
                "libclang.dylib"
            } else {
                "libclang.so"
            };
            if dir.join(name).is_file() {
                // Nothing else runs yet: this happens before any thread starts.
                unsafe { std::env::set_var("LIBCLANG_PATH", &dir) };
            }
        }
    }
    clang_sys::load()?;
    if !clang_getCursorBinaryOperatorKind::is_loaded() {
        return Err("libclang 17 or newer is required".into());
    }
    Ok(clang_sys::get_library().expect("library was just loaded"))
}

/// libclang keeps its function table per thread; every worker has to attach to it.
pub fn attach(lib: &Arc<SharedLibrary>) {
    clang_sys::set_library(Some(lib.clone()));
}

pub fn version() -> String {
    unsafe { take(clang_getClangVersion()) }
}

fn take(s: CXString) -> String {
    unsafe {
        let p = clang_getCString(s);
        let out = if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        };
        clang_disposeString(s);
        out
    }
}

pub struct Index(CXIndex);

impl Index {
    pub fn new() -> Index {
        unsafe { Index(clang_createIndex(0, 0)) }
    }

    pub fn parse(&self, file: &Path, args: &[String]) -> Result<Tu, CXErrorCode> {
        let file = CString::new(file.to_string_lossy().as_bytes()).unwrap();
        let args: Vec<CString> = args
            .iter()
            .map(|a| CString::new(a.as_bytes()).unwrap())
            .collect();
        let argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        let flags = CXTranslationUnit_DetailedPreprocessingRecord
            | CXTranslationUnit_KeepGoing
            | CXTranslationUnit_IgnoreNonErrorsFromIncludedFiles;
        let mut tu = ptr::null_mut();
        let rc = unsafe {
            clang_parseTranslationUnit2(
                self.0,
                file.as_ptr(),
                argv.as_ptr(),
                argv.len() as i32,
                ptr::null_mut(),
                0,
                flags,
                &mut tu,
            )
        };
        if rc == CXError_Success && !tu.is_null() {
            Ok(Tu(tu))
        } else {
            Err(rc)
        }
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        unsafe { clang_disposeIndex(self.0) }
    }
}

pub struct Tu(CXTranslationUnit);

#[derive(Default)]
pub struct Diagnostics {
    pub errors: usize,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: Option<String>,
}

impl Tu {
    pub fn cursor(&self) -> Cursor {
        Cursor(unsafe { clang_getTranslationUnitCursor(self.0) })
    }

    pub fn diagnostics(&self) -> Diagnostics {
        let mut result = Diagnostics::default();
        unsafe {
            for i in 0..clang_getNumDiagnostics(self.0) {
                let d = clang_getDiagnostic(self.0, i);
                if clang_getDiagnosticSeverity(d) >= CXDiagnostic_Error {
                    result.errors += 1;
                    if result.message.is_none() {
                        result.message = Some(take(clang_getDiagnosticSpelling(d)));
                        if let Some(loc) = file_loc(clang_getDiagnosticLocation(d)) {
                            result.file = Some(loc.file.path());
                            result.line = Some(loc.line);
                        }
                    }
                }
                clang_disposeDiagnostic(d);
            }
        }
        result
    }

    pub fn is_guarded(&self, file: File) -> bool {
        unsafe { clang_isFileMultipleIncludeGuarded(self.0, file.0) != 0 }
    }

    pub fn includes(&self) -> Vec<File> {
        extern "C" fn collect(
            file: CXFile,
            _stack: *mut CXSourceLocation,
            _depth: c_uint,
            data: CXClientData,
        ) {
            let out = unsafe { &mut *(data as *mut Vec<File>) };
            out.push(File(file));
        }
        let mut out = Vec::new();
        unsafe { clang_getInclusions(self.0, collect, &mut out as *mut _ as *mut c_void) };
        out
    }
}

impl Drop for Tu {
    fn drop(&mut self) {
        unsafe { clang_disposeTranslationUnit(self.0) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct File(CXFile);

impl File {
    pub fn is_null(self) -> bool {
        self.0.is_null()
    }

    pub fn path(self) -> String {
        let real = unsafe { take(clang_File_tryGetRealPathName(self.0)) };
        if !real.is_empty() {
            return real;
        }
        unsafe { take(clang_getFileName(self.0)) }
    }

    pub fn key(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy)]
pub struct Loc {
    pub file: File,
    pub offset: u32,
    pub line: u32,
}

#[derive(Clone, Copy)]
pub struct Cursor(CXCursor);

pub type Kind = CXCursorKind;

impl Cursor {
    pub fn kind(self) -> Kind {
        unsafe { clang_getCursorKind(self.0) }
    }

    pub fn is_null(self) -> bool {
        unsafe { clang_Cursor_isNull(self.0) != 0 }
    }

    pub fn is_invalid(self) -> bool {
        self.is_null() || unsafe { clang_isInvalid(self.kind()) != 0 }
    }

    pub fn spelling(self) -> String {
        unsafe { take(clang_getCursorSpelling(self.0)) }
    }

    pub fn usr(self) -> String {
        unsafe { take(clang_getCursorUSR(self.0)) }
    }

    pub fn type_spelling(self) -> String {
        unsafe { take(clang_getTypeSpelling(clang_getCursorType(self.0))) }
    }

    pub fn referenced(self) -> Option<Cursor> {
        let c = Cursor(unsafe { clang_getCursorReferenced(self.0) });
        (!c.is_invalid()).then_some(c)
    }

    pub fn canonical(self) -> Cursor {
        Cursor(unsafe { clang_getCanonicalCursor(self.0) })
    }

    pub fn definition(self) -> Option<Cursor> {
        let c = Cursor(unsafe { clang_getCursorDefinition(self.0) });
        (!c.is_invalid()).then_some(c)
    }

    pub fn semantic_parent(self) -> Cursor {
        Cursor(unsafe { clang_getCursorSemanticParent(self.0) })
    }

    pub fn is_definition(self) -> bool {
        unsafe { clang_isCursorDefinition(self.0) != 0 }
    }

    pub fn is_anonymous(self) -> bool {
        unsafe { clang_Cursor_isAnonymous(self.0) != 0 }
    }

    pub fn is_static(self) -> bool {
        unsafe { clang_Cursor_getStorageClass(self.0) == CX_SC_Static }
    }

    pub fn has_local_storage(self) -> bool {
        unsafe { clang_Cursor_hasVarDeclGlobalStorage(self.0) == 0 }
    }

    pub fn is_macro_function_like(self) -> bool {
        unsafe { clang_Cursor_isMacroFunctionLike(self.0) != 0 }
    }

    pub fn binary_op(self) -> CXBinaryOperatorKind {
        unsafe { clang_getCursorBinaryOperatorKind(self.0) }
    }

    pub fn unary_op(self) -> CXUnaryOperatorKind {
        unsafe { clang_getCursorUnaryOperatorKind(self.0) }
    }

    pub fn hash(self) -> u32 {
        unsafe { clang_hashCursor(self.0) }
    }

    pub fn same(self, other: Cursor) -> bool {
        unsafe { clang_equalCursors(self.0, other.0) != 0 }
    }

    pub fn arg_count(self) -> i32 {
        unsafe { clang_Cursor_getNumArguments(self.0) }
    }

    pub fn arg(self, i: u32) -> Cursor {
        Cursor(unsafe { clang_Cursor_getArgument(self.0, i) })
    }

    /// Location after macro expansion, except that tokens passed as macro
    /// arguments keep the position where they were written.
    pub fn location(self) -> Option<Loc> {
        file_loc(unsafe { clang_getCursorLocation(self.0) })
    }

    pub fn extent(self) -> Option<(Loc, Loc)> {
        let r = unsafe { clang_getCursorExtent(self.0) };
        let a = file_loc(unsafe { clang_getRangeStart(r) })?;
        let b = file_loc(unsafe { clang_getRangeEnd(r) })?;
        Some((a, b))
    }

    pub fn included_file(self) -> File {
        File(unsafe { clang_getIncludedFile(self.0) })
    }

    pub fn children(self) -> Vec<Cursor> {
        extern "C" fn push(c: CXCursor, _p: CXCursor, data: CXClientData) -> CXChildVisitResult {
            let out = unsafe { &mut *(data as *mut Vec<Cursor>) };
            out.push(Cursor(c));
            CXChildVisit_Continue
        }
        let mut out = Vec::new();
        unsafe { clang_visitChildren(self.0, push, &mut out as *mut _ as *mut c_void) };
        out
    }

    /// Fields of the struct or union this expression or declaration has as its type.
    pub fn record_fields(self) -> Vec<Cursor> {
        extern "C" fn push(c: CXCursor, data: CXClientData) -> CXVisitorResult {
            let out = unsafe { &mut *(data as *mut Vec<Cursor>) };
            out.push(Cursor(c));
            CXVisit_Continue
        }
        let ty = unsafe { clang_getCanonicalType(clang_getCursorType(self.0)) };
        let mut out = Vec::new();
        unsafe { clang_Type_visitFields(ty, push, &mut out as *mut _ as *mut c_void) };
        out
    }

    pub fn typedef_target(self) -> String {
        unsafe {
            take(clang_getTypeSpelling(clang_getTypedefDeclUnderlyingType(
                self.0,
            )))
        }
    }

    /// True for functions, pointers to functions and arrays of such pointers:
    /// anything a call can eventually go through.
    pub fn is_function_pointer(self) -> bool {
        unsafe {
            let mut ty = clang_getCanonicalType(clang_getCursorType(self.0));
            if matches!(ty.kind, CXType_ConstantArray | CXType_IncompleteArray) {
                ty = clang_getCanonicalType(clang_getArrayElementType(ty));
            }
            if ty.kind == CXType_Pointer {
                ty = clang_getCanonicalType(clang_getPointeeType(ty));
            }
            matches!(ty.kind, CXType_FunctionProto | CXType_FunctionNoProto)
        }
    }

    pub fn initializer(self) -> Option<Cursor> {
        let c = Cursor(unsafe { clang_Cursor_getVarDeclInitializer(self.0) });
        (!c.is_invalid()).then_some(c)
    }

    pub fn points_to_record(self) -> bool {
        unsafe {
            let ty = clang_getCanonicalType(clang_getCursorType(self.0));
            ty.kind == CXType_Pointer
                && clang_getCanonicalType(clang_getPointeeType(ty)).kind == CXType_Record
        }
    }

    pub fn const_record(self) -> bool {
        unsafe {
            let ty = clang_getCanonicalType(clang_getCursorType(self.0));
            ty.kind == CXType_Record && clang_isConstQualifiedType(ty) != 0
        }
    }

    pub fn type_kind(self) -> CXTypeKind {
        unsafe { clang_getCanonicalType(clang_getCursorType(self.0)).kind }
    }
}

fn file_loc(loc: CXSourceLocation) -> Option<Loc> {
    let mut file = ptr::null_mut();
    let (mut line, mut offset) = (0, 0);
    unsafe { clang_getFileLocation(loc, &mut file, &mut line, ptr::null_mut(), &mut offset) };
    if file.is_null() {
        return None;
    }
    Some(Loc {
        file: File(file),
        offset,
        line,
    })
}

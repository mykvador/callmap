#include <windows.h>
#include <dbghelp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void cleanup(void)
{
    SymCleanup(GetCurrentProcess());
}

__declspec(noinline) void trace_stack(void)
{
    void *frames[128];
    HANDLE process = GetCurrentProcess();
    USHORT count = CaptureStackBackTrace(1, 128, frames, NULL);
    static int initialized;
    if (!initialized) {
        SymSetOptions(SYMOPT_LOAD_LINES | SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS |
                      SYMOPT_FAIL_CRITICAL_ERRORS | SYMOPT_NO_PROMPTS);
        if (!SymInitialize(process, ".", TRUE))
            abort();
        atexit(cleanup);
        initialized = 1;
    }
    struct {
        SYMBOL_INFO entry;
        char space[MAX_SYM_NAME];
    } buffer = {0};
    SYMBOL_INFO *name = &buffer.entry;
    name->SizeOfStruct = sizeof(SYMBOL_INFO);
    name->MaxNameLen = MAX_SYM_NAME;
    for (USHORT i = 0; i < count; i++) {
        DWORD64 address = (DWORD64)frames[i] - 1, delta = 0;
        IMAGEHLP_LINE64 line = {0};
        line.SizeOfStruct = sizeof(line);
        DWORD offset = 0;
        if (!SymFromAddr(process, address, &delta, name))
            abort();
        if (!SymGetLineFromAddr64(process, address, &offset, &line))
            abort();
        char *file = strrchr(line.FileName, '\\');
        fprintf(stderr, "frame\t%s\t%s\t%lu\n", name->Name,
                file ? file + 1 : line.FileName, line.LineNumber);
        if (strcmp(name->Name, "main") == 0)
            return;
    }
    abort();
}

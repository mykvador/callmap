// @ts-check

// Token classes, shared with code.js.
export const PLAIN = 0;
export const COMMENT = 1;
export const STRING = 2;
export const NUMBER = 3;
export const KEYWORD = 4;
export const DIRECTIVE = 5;

const KEYWORDS = new Set(
  (
    "auto break case char const continue default do double else enum extern float for goto if " +
    "inline int long register restrict return short signed sizeof static struct switch typedef " +
    "union unsigned void volatile while _Alignas _Alignof _Atomic _Bool _Complex _Generic " +
    "_Noreturn _Static_assert _Thread_local alignas alignof bool constexpr false nullptr " +
    "static_assert thread_local true typeof typeof_unqual asm __asm__ __asm __attribute__ " +
    "__inline __inline__ __restrict __restrict__ __volatile__ __typeof__ __extension__ " +
    "__builtin_expect __label__"
  ).split(" "),
);

/** @param {number} c */
const isIdentStart = (c) => (c >= 97 && c <= 122) || (c >= 65 && c <= 90) || c === 95 || c === 36;
/** @param {number} c */
const isIdent = (c) => isIdentStart(c) || (c >= 48 && c <= 57);
/** @param {number} c */
const isDigit = (c) => c >= 48 && c <= 57;

/**
 * Whether the sign at `j` belongs to the number starting at `i`: 1e-9, 0x1p+3.
 * @param {string} line
 * @param {number} i
 * @param {number} j
 */
function exponent(line, i, j) {
  const prev = line[j - 1];
  const hex = line[i] === "0" && (line[i + 1] === "x" || line[i + 1] === "X");
  return hex ? prev === "p" || prev === "P" : prev === "e" || prev === "E";
}

/**
 * Colours one line. `inComment` says whether the line starts inside a block
 * comment; the return value says whether the next one does.
 *
 * @param {string} line
 * @param {boolean} inComment
 * @param {Uint8Array | null} out one class per UTF-16 unit, or null to only track state
 * @returns {boolean}
 */
export function lexLine(line, inComment, out) {
  const n = line.length;
  let i = 0;
  /** @param {number} from @param {number} to @param {number} cls */
  const mark = (from, to, cls) => {
    if (out) out.fill(cls, from, to);
  };

  if (inComment) {
    const end = line.indexOf("*/");
    if (end < 0) {
      mark(0, n, COMMENT);
      return true;
    }
    mark(0, end + 2, COMMENT);
    i = end + 2;
  }

  let lineStart = true;
  let include = false;
  while (i < n) {
    const c = line.charCodeAt(i);
    if (c === 32 || c === 9) {
      i++;
      continue;
    }
    if (c === 47 && line.charCodeAt(i + 1) === 47) {
      mark(i, n, COMMENT);
      return false;
    }
    if (c === 47 && line.charCodeAt(i + 1) === 42) {
      const end = line.indexOf("*/", i + 2);
      if (end < 0) {
        mark(i, n, COMMENT);
        return true;
      }
      mark(i, end + 2, COMMENT);
      i = end + 2;
      continue;
    }
    if (c === 35 && lineStart) {
      let j = i + 1;
      while (j < n && (line.charCodeAt(j) === 32 || line.charCodeAt(j) === 9)) j++;
      const k = j;
      while (j < n && isIdent(line.charCodeAt(j))) j++;
      const word = line.slice(k, j);
      include = word === "include" || word === "include_next" || word === "import";
      mark(i, j, DIRECTIVE);
      i = j;
      lineStart = false;
      continue;
    }
    lineStart = false;
    if (c === 34 || c === 39 || (c === 60 && include)) {
      const close = c === 60 ? 62 : c;
      let j = i + 1;
      while (j < n) {
        const d = line.charCodeAt(j);
        if (d === 92 && close !== 62) j += 2;
        else if (d === close) {
          j++;
          break;
        } else j++;
      }
      mark(i, Math.min(j, n), STRING);
      i = j;
      continue;
    }
    if (isDigit(c) || (c === 46 && isDigit(line.charCodeAt(i + 1)))) {
      let j = i + 1;
      while (j < n) {
        const d = line.charCodeAt(j);
        if (isIdent(d) || d === 46 || d === 39) j++;
        else if ((d === 43 || d === 45) && exponent(line, i, j)) j++;
        else break;
      }
      mark(i, j, NUMBER);
      i = j;
      continue;
    }
    if (isIdentStart(c)) {
      let j = i + 1;
      while (j < n && isIdent(line.charCodeAt(j))) j++;
      if (KEYWORDS.has(line.slice(i, j))) mark(i, j, KEYWORD);
      i = j;
      continue;
    }
    i++;
  }
  return false;
}

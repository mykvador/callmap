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
const isIdentStart = (c: number) => (c >= 97 && c <= 122) || (c >= 65 && c <= 90) || c === 95 || c === 36;
const isIdent = (c: number) => isIdentStart(c) || (c >= 48 && c <= 57);
const isDigit = (c: number) => c >= 48 && c <= 57;

function exponent(line: string, i: number, j: number) {
  const prev = line[j - 1];
  const hex = line[i] === "0" && (line[i + 1] === "x" || line[i + 1] === "X");
  return hex ? prev === "p" || prev === "P" : prev === "e" || prev === "E";
}

export function lexLine(line: string, inComment: boolean, out: Uint8Array | null): boolean {
  const n = line.length;
  let i = 0;
  const mark = (from: number, to: number, cls: number) => {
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

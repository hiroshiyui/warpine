# ADR-0100: The C SDK's strtod and math.h, the other PM modules' headers, extended attributes

- **Status:** Accepted; builds on ADR-0096–0099; float and long double, and C99's other math functions (addendum 2026-12-11); strtof / strtold, inttypes.h, wchar.h (addendum (2)); C99's last math functions and fenv.h (addendum (3))
- **Date:** 2026-11-21
- **Sources:**
  - The C standard (C11 7.12 and 7.22.1.3): `<math.h>` and `strtod`. IEEE 754 binary64.
  - The Intel 387 instruction set: `fsqrt`, `fsin`, `fcos`, `fptan`, `fpatan`, `fyl2x`, `f2xm1`, `fscale`, `fprem`, `frndint`.
  - IBM's *PM Programming Reference*: the profile, switch-list, program-start, file and font dialog, drag-and-drop, help and spooler calls and structures.
  - IBM's *Control Program Programming Reference*: the extended-attribute structures.
  - Warpine's code, for every layout it reads: `pm_switch.rs`, `pm_startapp.rs`, `pm_filedlg.rs`, `pm_fontdlg.rs`, `pm_drag.rs`, `helpmgr.rs`, `doscalls.rs` (EAs), and the constants in `src/`.

## Context

After ADR-0099 the SDK's TODO list held:
- `strtod` and `<math.h>`, the most common gaps in a ported program;
- headers for the PM modules besides PMWIN and PMGPI, whose calls Warpine serves and the def file lists;
- the extended-attribute structures, which `DosOpen`, `DosFindFirst` and `DosQueryPathInfo` take but the headers left opaque.

## Decision

1. **`strtod` and `atof` are correctly rounded** (`strtod.c`), the inverse of `dtoa.c`:
   - the decimal digits form a big integer D, and the value is D × 10^E exactly;
   - for E ≥ 0 the product is computed; for E < 0, D / 10^-E is divided out with 56–57 bits of quotient, by shifting the dividend up or (for very long inputs) the divisor;
   - the remainder and any digits past 800 are a sticky bit; the result is rounded once, ties to even, and assembled from its bits, subnormals included;
   - hexadecimal input, `inf`, `infinity` and `nan` are read too;
   - `ERANGE` is set for overflow, and for a non-zero input that rounds to zero.
2. **`<math.h>`** (`math.c`) gives the double functions:
   - **On the x87:** `sqrt`, `sin`, `cos`, `tan`, `atan`, `atan2`, `asin`, `acos`, `exp`, `log`, `log10`, `log2`, `pow`, `sinh`, `cosh`, `tanh`, `hypot` and `fmod`. They compute in 80-bit extended precision.
   - **Exact, on the bits:** `fabs`, `floor`, `ceil`, `trunc`, `round` (halves away from zero), `modf`, `frexp` and `ldexp`.
   - **The macros:** `isnan`, `isinf`, `isfinite`, `signbit`, `HUGE_VAL`, `INFINITY`, `NAN` and the `M_*` constants.
   - **Edge cases:** `pow` follows C's special cases (a zero base, an infinite exponent, a negative base with an integer exponent). Domain errors set `EDOM`, range errors `ERANGE`.
3. **The other PM modules' headers,** all included by `pm.h`:
   - **`os2/pmshl.h` (PMSHAPI):** the `Prf*` profile calls and `HINI_*`; the switch list (`SWCNTRL`, `SWENTRY`, `SWBLOCK`); `WinStartApp` / `WinTerminateApp` (`PROGDETAILS`).
   - **`os2/pmstddlg.h` (PMCTLS, PMDRAG):**
     `WinFileDlg` (`FILEDLG`, 328 bytes) and `WinFontDlg` (`FONTDLG`, 168 bytes); every `Drg*` call with `DRAGINFO`, `DRAGITEM`, `DRAGIMAGE` and `DRAGTRANSFER`, the `DM_*` messages and the `DO_*` / `DOR_*` values.
   - **`os2/pmhelp.h` (HELPMGR):** the help-instance calls, `HELPINIT` and `HELPTABLE`, some `HM_*` messages.
   - **`os2/pmspl.h` (PMSPL):** the `SplQm*` calls; `pm.h`'s `DEVOPENSTRUC` is now declared, not opaque.
4. **Extended attributes in `dos.h`:** `GEA2`, `GEA2LIST`, `FEA2`, `FEA2LIST` (packed to 1 byte), `EAOP2`, `DENA2`, `FEA_NEEDEA` and `ENUMEA_*`.
5. **`check-headers`** covers PMSHAPI, PMCTLS, HELPMGR, PMSPL and PMDRAG too. 622 calls are declared, and 1025 of the 1206 constants are compared with Warpine's, all equal.

## Warpine's choices (unverified)

- **Precision:** the x87 math functions are within about an ulp of the correctly rounded value, not always correctly rounded.
- **Ranges:** `sin`, `cos` and `tan` use the instructions' own range (|x| < 2^63).
- **`strtod`:** keeps 800 significant digits (further ones only decide rounding), and does not set `ERANGE` for subnormal results.
- **Help messages:** `HM_*` values other than `HM_DISPLAY_HELP`, `HM_SET_ACTIVE_WINDOW` and `HM_CONTROL` come from the reference without a Warpine constant to check them against.
- **Not yet declared:** the float and long double math variants, and the `Spl*Enum` / `Spl*Query` calls.

## Consequences

- **Ported code** that parses or computes with doubles builds against the SDK. `c_sdk_test` checks:
  - 21 `strtod` inputs against Python's `float()`, bit for bit: halfway cases, the smallest subnormal and its half, the largest double, hex, a 400-digit input;
  - 23 math results within an ulp, plus the exact functions and their error cases.
- **PM programs** can use profiles, the switch list, the standard dialogs, drag and drop and help from C.
  `c_pm_test` asserts each structure's size and key offsets against Warpine's.
  At run time it writes and reads a profile, makes drag string handles and a `DRAGINFO`, finds its frame's switch entry (`FCF_TASKLIST`), and queries its help instance.
- **Coverage:** of the def's entries for the covered modules, 38 are not declared yet (ADR-0098's 30, and the spooler's enumeration and query calls).
- **Tests:** `c_sdk_test` has 64 checks and `c_pm_test` 54, each passing with GCC and with clang.

## Addendum 2026-12-11: float and long double, and C99's other functions

**Context.** `<math.h>` had the `double` functions only.
Ported C code calls their `f` and `l` forms (`sqrtf`, `powl`), and C99's others (`copysign`, `fmin`, `lround`, `expm1` …).
libc++'s `<cmath>`, which ADR-0103's addendum proposes, declares all of them.

**Decision.** `sdk/libc/mathfl.c`, for 32-bit and WE programs (the x87 is there in long mode too):
1. **`long double`** is the x87's 80-bit type, so its functions are the x87's own instructions:
   - `frndint` under a rounding mode set in the control word (`truncl`, `floorl`, `ceill`, `rintl`);
   - `fxtract` (`frexpl`, `logbl`);
   - `fprem` / `fprem1` (`fmodl`, `remainderl`);
   - `f2xm1`, `fyl2x` and `fyl2xp1` for the exponentials and logarithms, `expm1l` and `log1pl` keeping a small argument's bits;
   - `fsin` / `fcos` / `fptan` / `fpatan`, reducing an argument past 2^63 as `math.c` does.

   The edge cases are `math.c`'s, at `long double`'s range (`powl` reaches 10^4000).
2. **`float`** functions are the `double` ones, rounded. A result past `float`'s range is a range error (`ERANGE`), as the `double` function's would be at `double`'s.
3. **C99's other functions** for all three types:
   `copysign`, `fmin` / `fmax` / `fdim`, `exp2`, `expm1`, `log1p`, `cbrt`, `asinh` / `acosh` / `atanh`, `rint` / `nearbyint` / `lrint` / `llrint` / `lround` / `llround`, `scalbn` / `scalbln`, `remainder`, `logb` / `ilogb`.
   Also `HUGE_VALF` / `HUGE_VALL`, `float_t` / `double_t`, `fpclassify`, `isnormal` and the comparison macros over the compilers' builtins.

**Consequences.**
- **`c_sdk_test`** has 77 checks:
  - `float` results within an ulp of the correctly rounded value;
  - `long double` ones to about 19 digits;
  - the rounding functions, C99's others and the classification macros;
  - `expf`'s overflow.
- **`we_hello`** checks `float` and `long double` math and a 64-bit `lround` in a WE program.
- **Not yet:** `fma`, `nextafter` / `nexttoward`, `remquo`, `erf` / `erfc`, `lgamma` / `tgamma`, `nan()`, `<fenv.h>`.
- **Warpine's own (unverified):**
  - a `float` function rounds its `double` result twice in rare cases;
  - `FP_ILOGB0` and `FP_ILOGBNAN` are both `INT_MIN`, as glibc's are on x86;
  - `lrint` / `lround` of a value past `long`'s range is what the conversion gives, with no `FE_INVALID`.

## Addendum 2026-12-11 (2): strtof and strtold, inttypes.h, wchar.h

**Context.** libc++ (ADR-0103's proposed addendum) includes C headers the SDK did not have, and ported C code calls `strtof` / `strtold` and prints `int64_t` with `PRId64`.

**Decision.**
1. **`strtof` and `strtold` are correctly rounded**, as `strtod` is, rather than rounding a `double` again (which ties to even wrongly when the `double` lands on a `float` half-way point).
   - `strtod.c`'s rounding step takes a format: `float`, `double`, and the x87's 80-bit `long double` (a 64-bit mantissa with its integer bit, exponents to ±16383, subnormals).
   - `long double`'s range needs bigger integers: 640 words, taken from the heap once per call so a thread's small stack holds them.
   - Its 67 quotient bits are taken in two divisions.
2. **`<inttypes.h>`** (C99 7.8): the `PRI*` / `SCN*` conversions, with `int64_t` as `long long` for 32-bit programs and `long` for WE ones; `imaxabs`, `imaxdiv`, `strtoimax`, `strtoumax`.
3. **`<wchar.h>`**:
   - `wint_t`, `mbstate_t`, `WEOF`;
   - the string functions that need no locale (`wcslen`, `wcscmp`, `wcsncmp`, `wcschr`, `wmem*`).

   `wchar_t` is the compiler's, 4 bytes by default. There are no wide streams or multibyte conversions yet.

**Consequences.**
- **`c_sdk_test`** has 84 checks:
  - `strtof` on a value just past a `float` half-way point, which reading through `double` gets wrong;
  - `strtold` against the compilers' `long double` constants;
  - `PRId64`, `strtoimax`, the `wchar_t` functions.
- **`we_hello`** checks `strtold` and `PRId64` in a WE program.
- **Warpine's own (unverified):** `strtof` / `strtold` set `ENOMEM` and read nothing when the heap cannot give their 10 KB; `mbstate_t`'s layout.

## Addendum 2026-12-11 (3): C99's last math functions and <fenv.h>

**Decision.**
1. **`fma`, `fmaf`, `fmal` are rounded once**, as C99 asks, though the x87 has no fused operation.
   - They live in `strtod.c` and use its big integers and its rounding step that takes a format.
   - The product of the two mantissas is exact (128 bits at most), and the addend is aligned to it exactly.
   - An addend wholly below what can change the rounding becomes a sticky bit there, and likewise a product below the addend: the same rounding, in a bounded number of bits.
2. **`nextafter` / `nexttoward` are exact, on the bits.** `long double`'s explicit integer bit is carried across the exponent when a step passes all ones or the integer bit.
3. **`remquo`:** the remainder as `remainder`, and the quotient's last three bits with its sign, taken from |x| mod 8|y| so a huge quotient needs no integer.
4. **`erf` / `erfc`:** the Taylor series below 1, and erfc's continued fraction above (Lentz's method), in `long double`.
5. **`tgamma` / `lgamma`**, in `long double`:
   - Stirling's series from 10 up, and the recurrence Γ(x) = Γ(x+n) / (x … (x+n−1)) below;
   - factorials exact for integers up to 27;
   - the reflection formula below 1/2, with sin(πx) taken after x is reduced by its nearest integer, exactly;
   - near 1 and 2, `lgamma` uses the series of log Γ(1+z), whose coefficients (−1)^k ζ(k)/k for k = 2…41 were computed to 30 digits with the Euler–Maclaurin sum.
6. **`nan()`** returns a quiet NaN.
7. **`<fenv.h>`**:
   - over the x87's control and status words, and SSE's `MXCSR` in WE programs, whose `float` / `double` arithmetic is SSE's;
   - the x87's encodings for the exception bits and rounding modes;
   - `fenv_t` is `fnstenv`'s 28 bytes and then `MXCSR`.
8. **`rint` / `lrint` follow the current rounding mode** (they forced round-to-nearest before), and `nearbyint` keeps the inexact flag as it was.

**Consequences.**
- Checked natively against glibc before going into the SDK:
  - `fma`, `fmaf`, `fmal`: 2.3 million random cases, bit for bit;
  - `nextafter` and `remquo`: a million each, exact;
  - `erf` / `erfc` within 1 ulp and `tgamma` within 1 ulp over −6 to 14;
  - `lgamma` within 4 ulps but next to its zeros on the negative axis (122 ulps at x ≈ −2.75, where it is 3e-5).
- **`c_sdk_test`** has 89 checks, among them `fma(1+2⁻³⁰, 1−2⁻³⁰, −1) = −2⁻⁶⁰`, which unfused arithmetic loses. **`we_hello`** checks `fesetround` reaching SSE.
- **Warpine's own (unverified):**
  - `remquo`'s quotient 0 (glibc: −8) for a negative multiple of 8;
  - `lgamma`'s accuracy right next to its negative zeros;
  - `nan()` ignores its string;
  - `feraiseexcept` sets the flags without trapping (the exceptions stay masked).


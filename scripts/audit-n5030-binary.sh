#!/usr/bin/env bash
set -euo pipefail

# Audit a Windows x86_64 PE binary for Intel Pentium Silver N5030 compatibility:
# 1. File exists and is pei-x86-64
# 2. Zero MinGW runtime DLL dependencies (no imported DLL starting with "lib")
# 3. Zero AVX / AVX2 / FMA / F16C / BMI1 / BMI2 / AVX-512 opcodes in disassembly

ALLOW_CPUID_DISPATCH=0
if [[ "${1:-}" == "--allow-cpuid-dispatch" ]]; then
  ALLOW_CPUID_DISPATCH=1
  shift
fi

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 [--allow-cpuid-dispatch] <path/to/binary.exe>" >&2
  exit 2
fi

EXE="$1"

if [[ ! -f "$EXE" ]]; then
  echo "FAIL: File not found: $EXE" >&2
  exit 1
fi

for tool in x86_64-w64-mingw32-objdump python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "FAIL: Required tool not found in PATH: $tool" >&2
    exit 1
  fi
done

FILE_SIZE="$(stat -c%s "$EXE")"

# 1. Verify PE32+ x86-64 format
OBJDUMP_HDR="$(x86_64-w64-mingw32-objdump -f "$EXE")"
if ! grep -qi "pei-x86-64" <<<"$OBJDUMP_HDR"; then
  echo "FAIL: $EXE is not pei-x86-64:" >&2
  echo "$OBJDUMP_HDR" >&2
  exit 1
fi

# 2. Verify zero lib*.dll runtime imports
DLL_LINES="$(x86_64-w64-mingw32-objdump -p "$EXE" | grep -i "DLL Name:" || true)"
DLL_LIST=()
BAD_DLLS=()
while IFS= read -r line; do
  [[ -z "$line" ]] && continue
  dll="$(sed -E 's/^[[:space:]]*DLL Name:[[:space:]]*//I; s/[[:space:]]+$//' <<<"$line")"
  [[ -z "$dll" ]] && continue
  DLL_LIST+=("$dll")
  if grep -qi "^lib" <<<"$dll"; then
    BAD_DLLS+=("$dll")
  fi
done <<<"$DLL_LINES"

echo "Imported DLLs (${#DLL_LIST[@]}):"
for dll in "${DLL_LIST[@]}"; do
  echo "  - $dll"
done

if (( ${#BAD_DLLS[@]} > 0 )); then
  echo "FAIL: Forbidden runtime DLL(s) starting with 'lib' found:" >&2
  printf '  - %s\n' "${BAD_DLLS[@]}" >&2
  exit 1
fi

# 3. Disassemble and scan exact instruction mnemonic column for forbidden N5030 opcodes
AUDIT_OUTPUT="$(
  x86_64-w64-mingw32-objdump -d "$EXE" | python3 -c '
import re
import sys

allow_cpuid = sys.argv[1] == "1"

# Prefix patterns for AVX / AVX2 / FMA / F16C / AVX-512 mnemonics
AVX_PREFIXES = (
    "vmov", "vadd", "vsub", "vmul", "vdiv",
    "vpxor", "vpand", "vpor", "vpadd", "vpsub", "vpmul",
    "vpbroadcast", "vinsert", "vextract", "vperm", "vbroadcast",
    "vpshuf", "vpsll", "vpsrl", "vpsra", "vblend", "vgather",
    "vcmp", "vfmadd", "vfmsub", "vfnmadd", "vfnmsub",
    "vrsqrt", "vrcp", "vsqrt", "vxor", "vand", "vor",
    "vpcmpeq", "vpcmpgt", "vpack", "vpunpck", "vshuf",
    "vfmaddsub", "vfmsubadd", "vround", "vmax", "vmin",
    "vabs", "vdp", "vhadd", "vhsub", "vlddqu", "vmaskmov",
    "vcvt", "vcomis", "vucomis", "vpmov", "vpblend", "vscatter",
    "vpinsr", "vpextr", "vpsadbw", "vphadd", "vphsub", "vpmadd",
    "vpalignr", "vptest", "vtest", "valign", "vexpand", "vcompress",
)

EXACT_AVX = {"vzeroupper", "vzeroall", "vcvtph2ps", "vcvtps2ph"}

# BMI1 / BMI2 exact mnemonics (with optional AT&T l/q size suffix)
BMI_EXACT = {
    "andn", "bextr", "blsi", "blsmsk", "blsr", "tzcnt",
    "bzhi", "mulx", "pdep", "pext", "rorx", "sarx", "shlx", "shrx",
}

SYM_RE = re.compile(r"^[0-9a-fA-F]+ <([^>]+)>:")
LINE_RE = re.compile(r"^\s*[0-9a-fA-F]+:\t([^\t]+)\t(.+)$")
REP_BSF_RE = re.compile(r"^f3 (4[0-9a-f] )?0f bc ")
PREFIX_TOKENS = {"lock", "rep", "repz", "repe", "repnz", "repne", "data16", "addr32", "rex", "rex.w", "notrack"}

def is_forbidden(mnemonic: str) -> bool:
    m = mnemonic.lower()
    if m in EXACT_AVX:
        return True
    if m.startswith(AVX_PREFIXES):
        return True
    if m in BMI_EXACT:
        return True
    if len(m) > 1 and m[-1] in ("l", "q") and m[:-1] in BMI_EXACT:
        return True
    return False

def is_cpuid_gated_sym(sym: str) -> bool:
    s = sym.lower()
    if "avx2" not in s:
        return False
    return ("memchr" in s) or ("aho_corasick" in s) or ("core_arch" in s)

cur_sym = ""
total_insns = 0
cpuid_gated_count = 0
rep_bsf_count = 0
violations = []

for raw_line in sys.stdin:
    sym_match = SYM_RE.match(raw_line)
    if sym_match:
        cur_sym = sym_match.group(1)
        continue
    match = LINE_RE.match(raw_line)
    if not match:
        continue
    hexbytes = match.group(1).strip().lower()
    rest = match.group(2).strip()
    if not rest:
        continue
    tokens = rest.split()
    idx = 0
    while idx < len(tokens) and tokens[idx].lower() in PREFIX_TOKENS:
        idx += 1
    if idx >= len(tokens):
        continue
    mnemonic = tokens[idx]
    total_insns += 1
    if is_forbidden(mnemonic):
        if allow_cpuid and is_cpuid_gated_sym(cur_sym):
            cpuid_gated_count += 1
        elif allow_cpuid and REP_BSF_RE.match(hexbytes):
            rep_bsf_count += 1
        else:
            if len(violations) < 20:
                violations.append((mnemonic, cur_sym, raw_line.rstrip()))
            else:
                violations.append(None)

actual_count = len(violations)
print(f"TOTAL_INSNS={total_insns}")
print(f"CPUID_GATED={cpuid_gated_count}")
print(f"REP_BSF={rep_bsf_count}")
print(f"VIOLATIONS={actual_count}")
for item in violations:
    if item is not None:
        print(f"OFFENDING: [{item[0]}] <{item[1]}> {item[2]}")
' "$ALLOW_CPUID_DISPATCH"
)"

TOTAL_INSNS="$(awk -F= '/^TOTAL_INSNS=/{print $2}' <<<"$AUDIT_OUTPUT")"
CPUID_GATED="$(awk -F= '/^CPUID_GATED=/{print $2}' <<<"$AUDIT_OUTPUT")"
REP_BSF="$(awk -F= '/^REP_BSF=/{print $2}' <<<"$AUDIT_OUTPUT")"
VIOLATIONS="$(awk -F= '/^VIOLATIONS=/{print $2}' <<<"$AUDIT_OUTPUT")"

if [[ "${VIOLATIONS:-1}" -ne 0 ]]; then
  echo "FAIL: Found $VIOLATIONS forbidden N5030 instruction(s) in $EXE (out of $TOTAL_INSNS scanned):" >&2
  grep '^OFFENDING:' <<<"$AUDIT_OUTPUT" >&2 || true
  exit 1
fi

echo "PASS: $EXE"
echo "  Format      : pei-x86-64"
echo "  File size   : $FILE_SIZE bytes"
echo "  DLL imports : ${#DLL_LIST[@]} (0 lib*.dll dependencies)"
if (( ALLOW_CPUID_DISPATCH == 1 )); then
  echo "  Instructions: $TOTAL_INSNS scanned, 0 unconditional violations ($CPUID_GATED cpuid-gated avx2, $REP_BSF rep-bsf compat)"
else
  echo "  Instructions: $TOTAL_INSNS scanned, 0 AVX/AVX2/FMA/F16C/BMI1/BMI2/AVX-512 violations"
fi

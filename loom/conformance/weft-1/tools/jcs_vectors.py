"""Run from this folder: python3 jcs_vectors.py > ../vectors/jcs.json. An independent RFC 8785 implementation (ECMAScript number form from Python's shortest repr) that writes the
CORE-001 vectors: each input as raw JSON text and its canonical form."""
import json, sys, hashlib, base64

def es_number(x):
    if x != x or x in (float('inf'), float('-inf')):
        raise ValueError
    if x == 0:
        return "0"
    neg = x < 0
    r = repr(abs(x))  # shortest round-trip digits
    if 'e' in r or 'E' in r:
        mant, exp = r.lower().split('e')
        exp = int(exp)
    else:
        mant, exp = r, 0
    if '.' in mant:
        ip, fp = mant.split('.')
    else:
        ip, fp = mant, ''
    digits = (ip + fp).lstrip('0')
    # decimal point position n: value = 0.digits * 10^n
    n = len(ip.lstrip('0')) + exp if ip.strip('0') else exp - (len(fp) - len(fp.lstrip('0')))
    digits = digits.rstrip('0')
    k = len(digits)
    if k <= n <= 21:
        s = digits + '0' * (n - k)
    elif 0 < n <= 21:
        s = digits[:n] + '.' + digits[n:]
    elif -6 < n <= 0:
        s = '0.' + '0' * (-n) + digits
    else:
        e = n - 1
        sign = '+' if e >= 0 else '-'
        s = digits[0] + ('.' + digits[1:] if k > 1 else '') + 'e' + sign + str(abs(e))
    return ('-' if neg else '') + s

def es_string(s):
    out = ['"']
    for ch in s:
        o = ord(ch)
        if ch == '"': out.append('\\"')
        elif ch == '\\': out.append('\\\\')
        elif ch == '\b': out.append('\\b')
        elif ch == '\t': out.append('\\t')
        elif ch == '\n': out.append('\\n')
        elif ch == '\f': out.append('\\f')
        elif ch == '\r': out.append('\\r')
        elif o < 0x20: out.append('\\u%04x' % o)
        else: out.append(ch)
    out.append('"')
    return ''.join(out)

def utf16(k):
    return k.encode('utf-16-be')

def canon(v):
    if v is None: return 'null'
    if v is True: return 'true'
    if v is False: return 'false'
    if isinstance(v, float): return es_number(v)
    if isinstance(v, str): return es_string(v)
    if isinstance(v, list): return '[' + ','.join(canon(x) for x in v) + ']'
    if isinstance(v, dict):
        return '{' + ','.join(es_string(k) + ':' + canon(v[k]) for k in sorted(v, key=utf16)) + '}'
    raise TypeError(type(v))

def parse(text):
    return json.loads(text, parse_int=float, parse_float=float)

INPUTS = [x.replace('@u', chr(92) + 'u') for x in [
    # RFC 8785 sec 3.2.4 sample with its numbers and strings.
    '{"numbers": [333333333.33333329, 1E30, 4.50, 2e-3, 0.000000000000000000000000001], "string": "@u20ac$@u000F@u000aA@u0027@u0042@u0022@u005c@u005c@u0022/", "literals": [null, true, false]}',
    # RFC 8785 sec 3.2.3 key ordering.
    '{"@u20ac": "Euro Sign", "@u000d": "Carriage Return", "@ufb33": "Hebrew Letter Dalet With Dagesh", "1": "One", "@ud83d@ude00": "Emoji: Grinning Face", "@u0080": "Control", "@u00f6": "Latin Small Letter O With Diaeresis"}',
    '{}', '[]', 'null', 'true', 'false', '0', '-0', '1', '-1', '0.1', '1.5', '-1.0',
    '1e21', '1e20', '1e-6', '1e-7', '123e-20', '9007199254740992', '9007199254740993', '18446744073709551615',
    '5e-324', '1.7976931348623157e308', '2.2250738585072014e-308', '100', '1E2', '0.000001', '12345678.9',
    '"@u0000@u001f@u007f"', '"@u2028@u2029"', '"caf@u00e9 @ud83d@ude80"', '"tab@u0009here@u000anew@u000dline@u000c@u0008"',
    '{"b": 1, "a": {"d": [3, 2, {"z": null, "y": true}], "c": "x"}}',
    '  { "a" : [ 1 , 2 ] ,"b":"  spaced  " }  ',
    '{"@ud800@udc00": 1, "@uffff": 2, "@ue000": 3}',
    '[[[]], {}, [{}], ""]',
    '{"weft":"1","op":"ask.open","n":[1.0,10.0,0.5]}',
    '-1e-7', '[0.30000000000000004, 1e-5, 25, 1.25e+25]',
]]

if __name__ != "__main__":
    INPUTS = INPUTS  # imported for canon() and parse()
out = []
for text in INPUTS:
    out.append({"input": text, "canonical": canon(parse(text))})
assert len(out) == 40, len(out)
if __name__ == "__main__":
    json.dump(out, sys.stdout, ensure_ascii=False, indent=1)
    print()

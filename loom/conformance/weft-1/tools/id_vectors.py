"""Run: python3 id_vectors.py (writes ../vectors/ids.json and uv.json). CORE-002 and CORE-020 vectors from an independent implementation: cid, rid and JCS of two submissions that differ
only in uv; the op and approval uv challenges."""
import json, hashlib, base64, sys
sys.path.insert(0, __import__('os').path.dirname(__file__))
from jcs_vectors import canon, parse

def hid(b):
    return 'sha256-' + base64.b32encode(hashlib.sha256(b).digest()).decode().rstrip('=').lower()

def jcs(v):
    # Submissions hold only strings, ints and objects here: parse through text to get floats as jcs_vectors does.
    return canon(parse(json.dumps(v)))

base = {"weft": "1", "op": "ask.open", "id": "op_01JFB3X7QK2V9D4M8N6P0R1S2T", "obj": "ask_01JFB3X7QJ8W2E5F7G9H1J3K4L",
        "space": "space:acme", "author": {"principal": "session:ana/Kaze#01JFB2C4", "device": "device:01JD9M2T7K3S4V5W6X7Y8Z9A0B",
        "sponsor": "person:ana"}, "at": "2026-12-17T09:14:03.120Z", "hlc": "2026-12-17T09:14:03.120Z.000003",
        "author_seq": 48211, "seen_seq": 90211, "fold_version": 1, "expect_head": None,
        "body": {"addressee": "person:ana", "headline": "Ship the café fix now?", "options": [{"id": "ship", "class": 1}]},
        "refs": ["weft:work/itm_01JF0A"], "taint": []}
cid = hid(jcs(base).encode())
out = []
for name, uv in [("with uv a", {"alg": "se-p256", "key": "uk_1", "value": "AAAA"}), ("with uv b", {"alg": "se-p256", "key": "uk_1", "value": "BBBB"})]:
    sub = dict(base)
    sub["cid"] = cid
    sub["sig"] = {"alg": "ed25519", "key": "dk_1", "value": "c2lnbmF0dXJl"}
    sub["uv"] = uv
    out.append({"name": name, "submission": sub, "jcs": jcs(sub), "cid": cid, "rid": hid(jcs(sub).encode())})
json.dump(out, open(__import__('os').path.join(__import__('os').path.dirname(__file__), '../vectors/ids.json'), 'w'), ensure_ascii=False, indent=1)

intent = {"approval_id": "apr_01KCTD0TESTVECT0R000000001", "ask": "ask_01KCTD0TESTVECT0R000000002",
          "channel_device": "device:01KCTD0TESTVECT0R000000003",
          "digest": hid(jcs({"verb": "dns.apply", "resource": "dns:example.org/zone", "args": {"ttl": 300}}).encode()),
          "expires_at": "2026-12-16T15:30:00.000Z", "requester": "agent:ana/Kaze#01KCTD0A/builder-26#01KCTD0B",
          "space": "space:acme"}
uvs = [
    {"name": "op challenge (the spike's vector)", "kind": "op", "cid": "sha256-" + "a" * 52,
     "challenge": hashlib.sha256(b"weft/1 uv\n" + ("sha256-" + "a" * 52).encode()).hexdigest()},
    {"name": "op challenge of the CORE-002 submission", "kind": "op", "cid": cid,
     "challenge": hashlib.sha256(b"weft/1 uv\n" + cid.encode()).hexdigest()},
    {"name": "approval challenge", "kind": "approval", "intent": intent,
     "challenge": hashlib.sha256(b"weft/1 approve\n" + jcs(intent).encode()).hexdigest()},
]
assert uvs[0]["challenge"] == "1da7b9d3ab302eb98af6c1c5538c81a5c3368db1d339f64c92a77f0be3ac123a"
json.dump(uvs, open(__import__('os').path.join(__import__('os').path.dirname(__file__), '../vectors/uv.json'), 'w'), ensure_ascii=False, indent=1)
print(cid, out[0]["rid"], out[1]["rid"], uvs[2]["challenge"])

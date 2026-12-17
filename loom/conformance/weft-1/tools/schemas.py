"""Run: python3 schemas.py ../schemas. Writes conformance/weft-1/schemas: the envelope, stamps, frames, the A0 op bodies and the projections."""
import json, os, sys
out = sys.argv[1]
os.makedirs(out + "/op", exist_ok=True); os.makedirs(out + "/object", exist_ok=True)
def w(name, obj):
    obj = {"$schema": "https://json-schema.org/draft/2020-12/schema", "$id": f"weft:schema/{name}", **obj}
    open(f"{out}/{name}.schema.json", "w").write(json.dumps(obj, indent=1, ensure_ascii=False) + "\n")
S = {"type": "string"}
def fmt(f): return {"type": "string", "format": f}
TS = fmt("weft-ts"); HASH = fmt("weft-hash"); PRINCIPAL = fmt("weft-principal"); REF = fmt("weft-ref")
UINT = {"type": "integer", "minimum": 0}
def obj(props, required=(), additional=False):
    return {"type": "object", "properties": props, "required": list(required), "additionalProperties": additional}
w("submission", {
  "title": "A weft/1 submission (spec 5.1, week1-contracts 2.1): what a device sends; never a stamp key.",
  **obj({
    "weft": {"const": "1"}, "op": fmt("weft-op"), "id": {"type": "string", "minLength": 4},
    "obj": {"type": "string", "minLength": 1}, "space": {"type": "string", "minLength": 1},
    "author": obj({"principal": PRINCIPAL, "device": {"type": "string", "minLength": 1}, "sponsor": PRINCIPAL,
                   "on_behalf_of": PRINCIPAL, "grant": REF}, ["principal", "device"]),
    "at": TS, "hlc": fmt("weft-hlc"), "author_seq": {"type": "integer", "minimum": 1}, "prev_author": HASH,
    "deps": {"type": "array", "items": HASH}, "seen_seq": UINT, "fold_version": {"type": "integer", "minimum": 1},
    "expect_head": {"anyOf": [{"type": "null"}, {"type": "object", "additionalProperties": HASH}]},
    "body": {"type": "object"}, "refs": {"type": "array", "items": {"anyOf": [REF, fmt("weft-blob")]}},
    "taint": {"type": "array", "items": S},
    "provenance": obj({"event_id": S, "adapter_sig": S}, ["event_id", "adapter_sig"]),
    "cid": HASH, "sig": obj({"alg": {"const": "ed25519"}, "key": S, "value": fmt("base64")}, ["alg", "key", "value"]),
    "uv": {"anyOf": [{"type": "null"}, {"$ref": "weft:schema/uv"}]},
  }, ["weft", "op", "id", "obj", "space", "author", "at", "hlc", "author_seq", "seen_seq", "fold_version", "body", "cid", "sig"])})
w("uv", {"title": "A uv proof in one of the two weft/1 formats (spec 9.1).", "oneOf": [
  obj({"alg": {"const": "se-p256"}, "key": S, "value": fmt("base64")}, ["alg", "key", "value"]),
  obj({"alg": {"const": "webauthn"}, "key": S, "authenticator_data": fmt("base64url"), "client_data_json": fmt("base64url"),
       "signature": fmt("base64url")}, ["alg", "key", "authenticator_data", "client_data_json", "signature"])]})
w("verdict", {"title": "A final verdict (week1-contracts 2.2).", "anyOf": [{"const": "accepted"}, obj({"conflict": S}, ["conflict"]),
  obj({"rejected": fmt("weft-reject"), "live": S}, ["rejected"])]})
w("stamp", {"title": "What the hub writes beside a submission; no hash covers it.",
  **obj({"rid": HASH, "hub_seq": {"type": "integer", "minimum": 1}, "hub_at": TS, "writer_epoch": {"type": "integer", "minimum": 1},
         "verdict": {"$ref": "weft:schema/verdict"}}, ["rid", "hub_seq", "hub_at", "writer_epoch", "verdict"])})
w("record", {"title": "A stored record: {submission, stamp}.",
  **obj({"submission": {"$ref": "weft:schema/submission"}, "stamp": {"$ref": "weft:schema/stamp"}}, ["submission", "stamp"])})
OBJS = {"type": "object", "additionalProperties": {"$ref": "weft:schema/object"}}
HEADED = {"type": "object", "additionalProperties": obj({"head": S, "state": {"$ref": "weft:schema/object"}}, ["head", "state"])}
w("frame", {"title": "One frame of a reader's delivery stream (spec 5.7).", "oneOf": [
  obj({"record": {"const": True}, "hub_seq": UINT, "hub_at": TS, "rid": HASH, "submission": {"type": "object"},
       "verdict": {"$ref": "weft:schema/verdict"}, "moved": {"type": "array", "items": S}, "objects": OBJS},
      ["record", "hub_seq", "hub_at", "rid", "submission", "verdict", "moved", "objects"]),
  obj({"scope_refresh": {"const": True}, "hub_seq": UINT, "objects": HEADED}, ["scope_refresh", "hub_seq", "objects"]),
  obj({"forget": {"const": True}, "hub_seq": UINT, "ids": {"type": "array", "items": S}}, ["forget", "hub_seq", "ids"]),
  obj({"snapshot": {"const": True}, "hub_seq": UINT, "objects": HEADED}, ["snapshot", "hub_seq", "objects"])]})
w("deliver", {"title": "A deliver answer: frames after the cursor and the watermark considered.",
  **obj({"writer_epoch": {"type": "integer", "minimum": 1}, "through_seq": UINT, "fold_version": {"type": "integer", "minimum": 1},
         "frames": {"type": "array", "items": {"$ref": "weft:schema/frame"}}}, ["writer_epoch", "through_seq", "fold_version", "frames"])})
OPTION = obj({"id": S, "class": {"type": "integer", "minimum": 0, "maximum": 4}}, ["id", "class"], additional=True)
# Op bodies the A0 folds judge: the fields the fold reads are typed and required where it needs them; lanes add the
# rest of their op's spec fields as their fold lands (A2 fills ask.open from spec 6.1.1).
bodies = {
 "ask.open": obj({"addressee": PRINCIPAL, "kind": {"enum": ["choice", "decision", "gate", "review", "task", "permission", "rating"]},
                  "options": {"type": "array", "items": OPTION}, "default": S, "deadline": TS,
                  "facts": {"type": "array", "items": REF}}, ["addressee"], additional=True),
 "ask.reword": obj({"facts": {"type": "array", "items": REF}}, additional=True),
 "ask.vet": obj({"revision": {"type": "integer", "minimum": 1}, "unresolved": {"type": "boolean"}, "timeout": {"type": "boolean"}}, additional=True),
 "ask.join": obj({"into": S}, ["into"], additional=True),
 "ask.answer": obj({"option": S}, ["option"], additional=True),
 "ask.supersede": obj({"option": S}, ["option"], additional=True),
 "fact.assert": obj({"version": UINT, "value": {}, "basis": {"enum": ["observed", "declared"]}, "observed_at": TS,
                     "valid_for_ms": {"anyOf": [{"type": "null"}, {"type": "integer", "minimum": 0}]}}, additional=True),
 "claim.take": obj({"item": S}, ["item"], additional=True),
 "claim.move": obj({"to": PRINCIPAL}, ["to"], additional=True),
 "msg.send": obj({"to": PRINCIPAL, "claims": {"type": "array", "items": S}}, ["to"], additional=True),
 "wait.arm": obj({"bound_to": REF, "deadline": TS}, ["bound_to", "deadline"], additional=True),
 "wait.fire": obj({"epoch": {"type": "integer", "minimum": 1}, "actions": {}}, additional=True),
 "wait.lease": obj({"device": S, "epoch": {"type": "integer", "minimum": 2}, "lease_until": {"type": "integer"}}, ["device", "epoch", "lease_until"]),
 "grant.activate": obj({"budget": UINT, "expires_at": {"anyOf": [{"type": "null"}, TS]}}, additional=True),
 "approval.give": obj({"grant": S, "intent": {"$ref": "weft:schema/approval-intent"}}, ["grant", "intent"], additional=True),
 "action.intent": obj({"approval": S, "executor": PRINCIPAL, "start_by": {"type": "integer"}}, ["approval", "executor"]),
 "action.started": obj({"executor": PRINCIPAL}, ["executor"]),
 "device.revoke": obj({"device": S}, ["device"], additional=True),
 "scope.create": obj({"objects": {"type": "array", "items": S}}, additional=True),
 "scope.add": obj({"principal": PRINCIPAL}, ["principal"]),
 "scope.remove": obj({"principal": PRINCIPAL}, ["principal"]),
 "policy.set": obj({"authorities": {"type": "object", "additionalProperties": {"anyOf": [{"type": "null"}, PRINCIPAL]}},
                    "fold_version": {"type": "integer", "minimum": 1}}),
 "recovery.window_open": obj({"length_ms": {"type": "integer", "minimum": 0, "maximum": 3600000}}),
 "device.enroll": obj({"device": fmt("weft-device"), "owner": S, "key": fmt("base64"), "seal_key": fmt("base64"),
                       "uv_key": {"$ref": "weft:schema/uv-key"}}, ["device", "key"]),
 "device.rotate": obj({"device": fmt("weft-device"), "key": fmt("base64"), "seal_key": fmt("base64")}, ["device", "key"]),
 "uv_key.pair": obj({"device": fmt("weft-device"), "key_id": S, "format": {"const": "webauthn"}, "rp_id": S, "origin": S,
                     "spki": fmt("base64")}, ["device", "key_id", "format", "rp_id", "origin", "spki"]),
 "service.enroll": obj({"service": PRINCIPAL, "device": fmt("weft-device"), "key": fmt("base64")}, ["service", "device", "key"]),
 "service.rotate": obj({"device": fmt("weft-device"), "key": fmt("base64")}, ["device", "key"]),
 "service.revoke": obj({"device": fmt("weft-device")}, ["device"]),
}
w("uv-key", {"title": "A uv key's public material at enrollment (spec 9.1): SPKI DER in base64.", "oneOf": [
  obj({"id": S, "format": {"const": "se-p256"}, "spki": fmt("base64")}, ["id", "format", "spki"]),
  obj({"id": S, "format": {"const": "webauthn"}, "rp_id": S, "origin": S, "spki": fmt("base64")}, ["id", "format", "rp_id", "origin", "spki"])]})
for op in ["ask.withdraw", "ask.close", "ask.explain", "ask.hold", "ask.default", "ask.escalate", "fact.retract",
           "claim.renew", "claim.release", "claim.lapse", "msg.accept", "wait.done", "wait.cancel", "wait.timeout",
           "grant.revoke", "grant.expire", "approval.void", "approval.expire", "action.lapsed", "action.result",
           "recovery.window_close"]:
    bodies[op] = {"type": "object"}
for op, b in bodies.items():
    w("op/" + op, {"title": f"The body of {op}.", **b})
w("approval-intent", {"title": "The seven-field approval intent (spec 9.1, 6.3.6): one byte form under JCS.",
  **obj({"approval_id": fmt("weft-approval-id"), "ask": fmt("weft-ask-id"), "channel_device": fmt("weft-device"),
         "digest": HASH, "expires_at": TS, "requester": PRINCIPAL, "space": fmt("weft-space")},
        ["approval_id", "ask", "channel_device", "digest", "expires_at", "requester", "space"])})
I64 = {"type": "integer"}; OPT_I64 = {"anyOf": [{"type": "null"}, I64]}; OPT_S = {"anyOf": [{"type": "null"}, S]}; B = {"type": "boolean"}
proj = {
 "ask": obj({"type": {"const": "ask"}, "asker": S, "addressee": S, "kind": S,
             "state": {"enum": ["vetting", "open", "needs_rewrite", "held", "confirmed", "defaulted", "escalated", "withdrawn", "closed", "superseded", "joined"]},
             "revision": {"type": "integer", "minimum": 1}, "facts": {"type": "array", "items": {"type": "array"}},
             "vetted": OPT_I64, "unvetted": B, "opened_at": I64, "deadline": OPT_I64, "default": OPT_S,
             "options": {"type": "object", "additionalProperties": {"type": "integer", "minimum": 0, "maximum": 4}},
             "answer": OPT_S, "by_default": B, "follow_up": B, "joined_into": OPT_S, "effect_waits": B, "legacy": B},
            ["type", "asker", "addressee", "kind", "state", "revision", "facts", "vetted", "unvetted", "opened_at", "options", "by_default", "follow_up", "effect_waits"]),
 "fact": obj({"type": {"const": "fact"}, "authority": OPT_S, "version": UINT, "value": {}, "basis": {"enum": ["observed", "derived", "declared", "claimed"]},
              "observed_at": I64, "valid_for_ms": OPT_I64, "retracted": B,
              "claims": {"type": "array", "items": obj({"by": S, "value": {}, "at": I64}, ["by", "value", "at"])}},
             ["type", "authority", "version", "value", "basis", "observed_at", "retracted", "claims"]),
 "claim": obj({"type": {"const": "claim"}, "holder": S, "item": S, "released": B}, ["type", "holder", "item", "released"]),
 "message": obj({"type": {"const": "message"}, "from": S, "to": S, "claims": {"type": "array", "items": S}, "accepted": B}, ["type", "from", "to", "claims", "accepted"]),
 "wait": obj({"type": {"const": "wait"}, "armed_by": S, "bound_to": S, "deadline": I64,
              "state": {"enum": ["armed", "fired", "done", "timed_out", "cancelled"]},
              "evaluator": obj({"device": S, "epoch": UINT, "until": I64}, ["device", "epoch", "until"]), "planned": {"type": "array"}},
             ["type", "armed_by", "bound_to", "deadline", "state", "evaluator", "planned"]),
 "grant": obj({"type": {"const": "grant"}, "grantor": S, "budget": UINT, "reserved": UINT, "revoked_at": OPT_I64, "expires_at": OPT_I64, "expired": B},
              ["type", "grantor", "budget", "reserved", "expired"]),
 "approval": obj({"type": {"const": "approval"}, "approver": S, "grant": S, "expires_at": I64, "consumed": B, "voided": B, "expired": B},
                 ["type", "approver", "grant", "expires_at", "consumed", "voided", "expired"]),
 "intent": obj({"type": {"const": "intent"}, "approval": S, "grant": S, "executor": S, "at": I64, "start_by": I64, "started": B, "lapsed": B, "result": {}},
               ["type", "approval", "grant", "executor", "at", "start_by", "started", "lapsed"]),
 "scope": obj({"type": {"const": "scope"}, "creator": S, "objects": {"type": "array", "items": S}, "readers": {"type": "array", "items": S}},
              ["type", "creator", "objects", "readers"]),
}
for t, p in proj.items():
    w("object/" + t, {"title": f"The {t} projection.", **p})
w("object", {"title": "Any projection, by its type.", "oneOf": [{"$ref": f"weft:schema/object/{t}"} for t in proj]})

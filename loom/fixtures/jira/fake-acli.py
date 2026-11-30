#!/usr/bin/env python3
"""A stand-in for the Atlassian CLI in loom's tests: one Jira project kept in a JSON file ($FAKE_ACLI_STATE), every
call appended to $FAKE_ACLI_LOG (argv and stdin), so a test can check what reached Jira."""
import json
import os
import re
import sys

state_path = os.environ["FAKE_ACLI_STATE"]
args = sys.argv[1:]
stdin = sys.stdin.read() if "/dev/stdin" in args else ""
with open(os.environ["FAKE_ACLI_LOG"], "a") as log:
    log.write(json.dumps({"argv": args, "stdin": stdin}) + "\n")
with open(state_path) as f:
    state = json.load(f)


def save():
    with open(state_path, "w") as f:
        json.dump(state, f)


def flag(name):
    return args[args.index(name) + 1] if name in args else None


def out(v):
    print(json.dumps(v))
    sys.exit(0)


if args[:3] == ["jira", "auth", "status"]:
    if state.get("logged_out"):
        print("✗ Not authenticated: run acli jira auth login", file=sys.stderr)
        sys.exit(1)
    print("✓ Authenticated\n  Site: " + state["site"] + "\n  Authentication Type: oauth_global")
    sys.exit(0)

issues = state["issues"]
cmd = args[2] if len(args) > 2 else ""
if cmd == "search":
    jql, fields = flag("--jql"), flag("--fields").split(",")
    chosen = list(issues.values())
    m = re.search(r'labels = "([^"]+)"', jql)
    if m:
        keys = re.search(r"key in \(([^)]*)\)", jql)
        keys = [k.strip() for k in keys.group(1).split(",")] if keys else []
        marked = "written by loom" in jql
        chosen = [i for i in chosen if m.group(1) in i["labels"] or i["key"] in keys
                  or (marked and "written by loom" in json.dumps(i.get("description")))]
    one = re.search(r"^key = ([A-Z]+-[0-9]+)", jql)
    if one:
        if one.group(1) not in issues:
            print("Issue does not exist or you do not have permission to see it.", file=sys.stderr)
            sys.exit(1)
        chosen = [issues[one.group(1)]]
    if "updated >=" in jql:
        chosen = [i for i in chosen if i.get("comments")]
    rows = []
    for i in sorted(chosen, key=lambda i: int(i["key"].split("-")[1])):
        f = {"summary": i["summary"], "labels": i["labels"], "issuetype": {"name": i["type"]},
             "status": {"name": i["status"], "statusCategory": {"key": "done" if i["status"] == "Done" else "indeterminate"}},
             "assignee": {"accountId": i["assignee"], "displayName": i["assignee"]} if i.get("assignee") else None}
        if "description" in fields:
            f["description"] = i.get("description")
        rows.append({"key": i["key"], "id": i["key"], "fields": f})
    out(rows or [None])
if cmd == "create":
    if flag("--assignee") and "@" not in flag("--assignee"):
        sys.stderr.write("✗ Error: invalid format for assignee email: mail: missing '@' or angle-addr\n")
        sys.exit(1)
    state["next"] = state.get("next", 1)
    if flag("--from-json"):
        # `acli jira workitem create --generate-json`: the fields as JSON, extra fields under additionalAttributes.
        body = json.loads(stdin)
        unknown = set(body) - {"projectKey", "type", "summary", "description", "labels", "parentIssueId",
                               "assignee", "additionalAttributes"}
        if unknown:
            print("fake acli: create JSON has no field " + ", ".join(sorted(unknown)), file=sys.stderr)
            sys.exit(1)
        key = "%s-%d" % (body["projectKey"], state["next"])
        issues[key] = {"key": key, "summary": body["summary"], "type": body["type"], "status": "To Do",
                       "labels": body.get("labels", []), "assignee": body.get("assignee"),
                       "description": body["description"], "parent": body.get("parentIssueId"),
                       "duedate": body.get("additionalAttributes", {}).get("duedate")}
    else:
        key = "%s-%d" % (flag("--project"), state["next"])
        issues[key] = {"key": key, "summary": flag("--summary"), "type": flag("--type"), "status": "To Do",
                       "labels": flag("--label").split(",") if flag("--label") else [], "assignee": flag("--assignee"),
                       "description": json.loads(flag("--description")), "parent": flag("--parent")}
    state["next"] += 1
    save()
    out({"key": key, "id": "1"})
if cmd == "edit":
    body = json.loads(stdin)
    # acli's edit JSON (`acli jira workitem edit --generate-json`, 1.3.x) has no raw-field map: no due date, priority
    # or custom field can be changed on an existing issue, so anything else is refused as acli would ignore it.
    unknown = set(body) - {"issues", "summary", "description", "assignee", "labelsToAdd", "labelsToRemove", "type"}
    if unknown:
        print("fake acli: edit JSON has no field " + ", ".join(sorted(unknown)), file=sys.stderr)
        sys.exit(1)
    for key in body["issues"]:
        i = issues[key]
        for k in ("summary", "description", "assignee"):
            if k in body:
                i[k] = body[k]
        i["labels"] += [l for l in body.get("labelsToAdd", []) if l not in i["labels"]]
        i["labels"] = [l for l in i["labels"] if l not in body.get("labelsToRemove", [])]
    save()
    out({"totalCount": len(body["issues"]), "successCount": len(body["issues"])})
if cmd == "transition":
    issues[flag("--key")]["status"] = flag("--status")
    save()
    out({"ok": True})
if cmd == "comment" and len(args) > 3 and args[3] == "create":
    comments = issues[flag("--key")].setdefault("comments", [])
    comments.append({"id": str(len(comments) + 1), "body": flag("--body")})
    save()
    out({"ok": True})
if cmd == "comment":
    out({"comments": issues[flag("--key")].get("comments", [])})
print("fake acli: unknown call " + " ".join(args), file=sys.stderr)
sys.exit(2)

"use strict";
(function () {
  const KEY = "loom_guest_token";
  const REFRESH_MS = 10000;
  const $ = (id) => document.getElementById(id);

  if (location.hash.length > 1) {
    try { sessionStorage.setItem(KEY, decodeURIComponent(location.hash.slice(1))); } catch (e) { /* private mode */ }
    history.replaceState(null, "", location.pathname);
  }
  let token = null;
  try { token = sessionStorage.getItem(KEY); } catch (e) { token = null; }

  function say(text, error) {
    $("status").textContent = text;
    $("status").className = error ? "error" : "";
  }

  async function call(method, path, body) {
    const res = await fetch(path, {
      method,
      headers: Object.assign({ Authorization: "Bearer " + token }, body ? { "Content-Type": "application/json" } : {}),
      body: body ? JSON.stringify(body) : undefined,
      cache: "no-store",
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error((data.error && data.error.message) || res.status + " " + res.statusText);
    return data;
  }

  function messageItem(m) {
    const li = document.createElement("li");
    const meta = document.createElement("div");
    meta.className = "meta";
    const parts = [m.id, "from " + (m.from_name || m.from_actor), "to " + m.to, m.kind || "fyi", m.at];
    if (m.reply_to) parts.push("re " + m.reply_to);
    if (m.work) parts.push(m.work);
    meta.textContent = parts.join(" · ");
    const text = document.createElement("div");
    text.className = "text";
    text.textContent = m.text;
    li.append(meta, text);
    return li;
  }

  function fill(list, items, empty) {
    list.replaceChildren(...items);
    if (!items.length) {
      const li = document.createElement("li");
      li.className = "muted";
      li.textContent = empty;
      list.append(li);
    }
  }

  let newestUnread = null;

  async function refresh() {
    if (!token) {
      say("No guest token: open the link `loom room guest add` printed.", true);
      return;
    }
    try {
      const room = await call("GET", "/api/guest/room");
      $("who").textContent = "You are “" + room.me + "” in the room (a guest).";
      fill($("members"), room.members.map((m) => {
        const li = document.createElement("li");
        li.textContent = m.handle + " · " + m.kind + " · " + m.status;
        return li;
      }), "Nobody else is here.");
      fill($("unread"), room.unread.map(messageItem), "No unread messages.");
      newestUnread = room.unread.length ? room.unread[room.unread.length - 1].id : null;
      $("mark-read").disabled = !newestUnread;
      fill($("recent"), room.recent.map(messageItem), "No recent messages.");
      if ($("status").className === "error") say("");
    } catch (e) {
      say("Could not load the room: " + e.message, true);
    }
  }

  $("mark-read").addEventListener("click", async () => {
    if (!newestUnread) return;
    try {
      const r = await call("POST", "/api/guest/read", { upto: newestUnread });
      say("Marked " + r.marked.length + " message(s) read.");
      await refresh();
    } catch (e) {
      say("Could not mark read: " + e.message, true);
    }
  });

  $("send").addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const body = { text: $("text").value, kind: $("kind").value };
    const to = $("to").value.trim();
    const replyTo = $("reply-to").value.trim();
    if (to) body.to = to;
    if (replyTo) body.reply_to = replyTo.toUpperCase();
    try {
      const sent = await call("POST", "/api/guest/messages", body);
      say("Sent " + sent.id + " to " + sent.to + ".");
      $("text").value = "";
      $("reply-to").value = "";
      await refresh();
    } catch (e) {
      say("Not sent: " + e.message, true);
    }
  });

  refresh();
  setInterval(refresh, REFRESH_MS);
})();

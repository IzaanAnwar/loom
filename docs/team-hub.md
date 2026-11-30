# The team hub

The hub is one small server (`loom hub serve`) that holds the team board, the team room and team insights. Each
laptop keeps its own loom and stays the source of truth; it links to the hub and sends only shared facts (item
stages, PRs, deploys, releases, decisions, usage totals), never code, chats, transcripts or secrets. If the hub is
down, laptops keep working and catch up later.

## Join the hub (each person, about 5 minutes)

1. **Install loom** on your laptop as the README says (the plugin and `make -C loom install`), and run
   `loom config init` once.
2. **Reach the hub.** Open the hub's address in your browser (your team gives it to you; if it is on a private
   network, connect to that network first).
3. **Sign in** with your work account. The hub lets in only people its admin added and verified emails in the
   team's allowed domains; anyone else is refused.
4. **Make a laptop token** on the team board (Laptop tokens → New laptop token, one per laptop). It is shown once:
   copy it.
5. **Link the laptop:**

   ```sh
   loom link join https://<hub address>     # paste the token, then Enter and Ctrl-D
   loom link sync                           # one pass now; while loom's local server runs it syncs by itself
   loom link status                         # the hub, facts queued, the last pass
   ```

   Your items, PRs and decisions appear on the team board after the next pass. Outcomes assigned to you on the
   team board arrive on your laptop's board.

To stop: `loom link leave` on the laptop, and revoke the token on the team board.

## Run the hub

The container file is `deploy/Dockerfile` and the Helm chart `deploy/helm/loom-hub`. Set your values in your
own values file: image, `hub.oidc.*` (issuer, client id, the public URL, allowed email domains), the ingress, and
the client secret as an existing Secret (`hub.oidc.clientSecret.existingSecret`), never in values.

Sign-in uses any OpenID Connect provider; the redirect is `<public URL>/hub/callback`. Microsoft Entra ID sends
no `email_verified` claim, so with Entra set `hub.oidc.trustEmail: true` and use the tenant's own issuer
(`https://login.microsoftonline.com/<tenant id>/v2.0`); the hub refuses to trust emails from a multi-tenant
issuer. Without an issuer the hub runs without browser sign-in: laptops still link with tokens made on the hub's
host (`loom hub person add`, `loom hub token new`).

### Backups

With `backup.enabled`, a sidecar copies the database every `backup.intervalSeconds` (default daily) with
`loom hub backup` (`VACUUM INTO`, consistent while the hub runs) to its own volume, keeping the newest
`backup.keep` copies as `/backups/hub-<UTC time>.db`. Copy them off the cluster if the volume must survive the
cluster.

Check a backup without touching the live hub (in the backup container):

```sh
f=$(ls -1t /backups/hub-*.db | head -1); cp "$f" /tmp/check.db
loom hub person list --db /tmp/check.db            # opens and reads it
loom hub serve --db /tmp/check.db --bind 127.0.0.1:7980 &
sleep 2; curl -fsS http://127.0.0.1:7980/healthz; kill %1; rm -f /tmp/check.db*
```

Restore (the hub stops for a minute; laptops queue facts and resend them):

1. Scale the hub to 0 replicas and wait for the pod to go.
2. Run a one-off pod (the hub image, same user) mounting both volumes, and in it:
   `cp /backups/hub-<time>.db /data/hub.db.restore && rm -f /data/hub.db-wal /data/hub.db-shm && mv /data/hub.db.restore /data/hub.db`.
3. Delete the one-off pod and scale the hub back to 1. `/healthz` answers and the board shows the restored data;
   laptops resend what they queued since the backup.

Revision: <the commit SHA the audit read: the release head or the merge commit>
Change: <what deploys with it: migrations, flags, config, jobs that run at start>
Data read: <read-only queries against prod data and what they returned: row counts, empty tables, sync cursors, flag values>
First minute: <what happens the minute it deploys: startup jobs, backfills, old clients against the new API and new clients against the old>
Rollback: <how it rolls back, and whether the data written by then still allows it>
Result: <safe to deploy, or what has to happen first>
Audited by: <loom actor or person who ran the audit>

<optional notes: what the audit could not see and why that is acceptable>

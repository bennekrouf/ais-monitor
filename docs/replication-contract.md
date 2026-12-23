# Replication monitor: the row format the Replication tab reads

The **Replication** tab shows the health of a SQL Server transactional
replication. AIS Monitor does not query SQL Server itself: a *monitor* that
runs next to the replication records a check at regular intervals, and the tab
reads the latest one. Any monitor that writes the format below works, whatever
database is replicated.

## Where the checks go

- A **Delta table in a Microsoft Fabric Lakehouse**. By default it is named
  `health_replication_db`. Another name can be set per profile ("Replication
  monitor table"): letters, digits and underscores only.
- **One check = one Delta commit adding one Parquet file holding one row.**
  The tab reads the file added by the newest commit. Commits that add no file
  (optimize, vacuum) are skipped, up to 10 of them.
- The tab reads the Lakehouse's OneLake files, never its SQL endpoint. A reader
  needs the **Viewer** role on the Fabric workspace.
- When the profile names no Lakehouse, the tab looks through every Fabric
  workspace the user can see for a Lakehouse holding the table. It prefers the
  one whose workspace or Lakehouse name carries the profile's environment
  (`prd`/`prod`, `stg`/`uat`/`preprod`, `dev`, `tst`/`qa`, taken from the
  profile's resource group). A name without an environment counts as
  production.

## The last 30 days

The tab's **Last 30 days** view reads every data file the table received in
that time (not the Delta log, which by default only goes back that far), and
gives the KPIs per day: latency, fault-free checks, monitor warnings (an
`overall_status` other than `success`, counted apart), monitor coverage,
distribution errors and tables that differed from the source. Each file is
read once; what the view needs from it is cached on the machine. The first
load is long for a monitor that runs every minute (about 43,000 files). A
`VACUUM` or a retention job that deletes files shortens the history.

## The row

| Column | Type | Required | Meaning |
|---|---|---|---|
| `timestamp` | string, RFC 3339 **with offset** | yes | When the monitor ran this check, e.g. `2026-12-09T12:57:02Z`. Drives "Last check" and the silent-monitor warning. |
| `overall_status` | string | yes | `success` when the monitor found nothing wrong; any other value shows as "Attention · <value>". |
| `has_failures` | boolean | no | `true` marks the check as unhealthy whatever the status says. |
| `operations` | struct (JSON object) | yes | The results of each part of the check, below. |

Every entry of `operations` is an object with a `data` array of rows. Missing
entries or fields show as empty rather than failing the view.

### `operations.subscription_status.data[]`

Usually the output of `sp_replmonitorhelpsubscription`.

| Field | Type | Meaning |
|---|---|---|
| `publication` | string | Publication name |
| `subscriber_db` | string | Subscriber database |
| `status_text` | string | Agent status as text: `In progress`, `Failed`, `Retrying`… |
| `latency` | integer, seconds | Latency between publisher and subscriber |
| `latencythreshold` | integer, seconds | Threshold set on the publication; above it the row is flagged |
| `last_distsync` | string | Last synchronisation of the Distribution Agent |

### `operations.publication_status.data[]`

Usually the output of `sp_replmonitorhelppublication`.

| Field | Type | Meaning |
|---|---|---|
| `publication` | string | Publication name |
| `publisher_db` | string | Published database |
| `status_text` | string | Status as text |
| `last_distsync` | string | Last synchronisation |
| `warning` | integer | Replication monitor warning bitmask; non-zero is shown |

### `operations.article_comparison.data[]`

Row counts of each replicated table compared with its source. Only rows with a
non-zero difference are shown, largest first.

| Field | Type | Meaning |
|---|---|---|
| `Article_Name` (or `article_name`, `article`, `name`) | string | Table |
| `RowsDiff` (or `rows_diff`, `RowDiff`) | integer | Source rows minus subscriber rows |

### `operations.failure_sync_articles.data[]`

Tables whose synchronisation failed. Each row names the table with
`Article_Name` (or `article_name`, `article`, `name`); a row without a name is
shown as its JSON.

### `operations.distribution_history`

| Field | Type | Meaning |
|---|---|---|
| `error_count` | integer | Distribution errors since the previous check |
| `data[].CommandDate` | string | When the agent logged the message |
| `data[].MessageText` | string | The message, as in `MSdistribution_history.comments` |

The five most recent messages are shown. Performance reports (`<stats …>` XML)
are summarised as "Agent report: N commands in S s (R/s)".

## Time zones

Write `timestamp` in UTC or with its real offset. SQL Server returns the
replication monitor's dates (`last_distsync`, `CommandDate`) in the server's
local time with no offset; convert them to UTC, or write them with the
server's offset, so they can be compared with the rest of the platform.

## Example

```json
{
  "timestamp": "2026-12-09T12:57:02Z",
  "overall_status": "success",
  "has_failures": false,
  "operations": {
    "subscription_status": { "data": [
      { "publication": "ERP-PRD-Publication", "subscriber_db": "erp-prd-replica",
        "status_text": "In progress", "latency": 3, "latencythreshold": 30,
        "last_distsync": "2026-12-09T12:57:00Z" }
    ]},
    "publication_status": { "data": [
      { "publication": "ERP-PRD-Publication", "publisher_db": "erpprd",
        "status_text": "In progress", "last_distsync": "2026-12-09T12:57:00Z",
        "warning": 0 }
    ]},
    "article_comparison": { "data": [] },
    "failure_sync_articles": { "data": [] },
    "distribution_history": { "error_count": 0, "data": [
      { "CommandDate": "2026-12-09T12:57:00Z",
        "MessageText": "4 transaction(s) with 7 command(s) were delivered." }
    ]}
  }
}
```

## Writing a monitor

A minimal monitor, scheduled every few minutes (a Fabric notebook, or a SQL
Agent job with a script), runs against the distributor:

1. `sp_replmonitorhelpsubscription` and `sp_replmonitorhelppublication` on the
   `distribution` database, for the two status sections;
2. the latest rows of `MSdistribution_history` for `distribution_history`;
3. optionally, a row count per article on publisher and subscriber for
   `article_comparison`;

then appends one row in the format above to the Lakehouse table. If the monitor
stops, the tab says so once the last check is older than the profile's limit
(15 minutes by default), so an old "Healthy" is not taken for a current one.

# Changelog

What changed in each release of **AIS Monitor**, the operational console for
Azure Logic Apps Standard workflow chains — and of its terminal companion,
`ais-monitor-tui`.

The public version of this page — with the download for each release — lives at
<https://mayorana.ch/en/apps/ais-monitor/releases>. It is generated from this
file by `scripts/changelog_to_json.py`, so this file is the only place a
release note is written.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versioning: [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Each heading is dated on the day its tag was pushed. Releases that carried only
build or packaging work say so rather than being hidden: the version numbers a
user sees in the update prompt should all be accounted for.

## [0.3.62] - 2026-12-23

### Changed

- **Replication**, **Last 30 days**: checks with a real fault (failure, latency
  over threshold, table not synchronised, distribution error) are now counted
  apart from warnings the monitor raises by itself, so a warning no longer
  lowers the share of good checks.

## [0.3.61] - 2026-12-23

### Added

- The **Replication** tab has a **Last 30 days** view: healthy checks and why
  others were not, latency per publication, monitor coverage, distribution
  errors and tables that differed from the source, in total and day by day.
  The first load of a month takes several minutes; later ones only read what
  is new.

## [0.3.60] - 2026-12-16

### Changed

- Packaging only — no user-visible change.

## [0.3.59] - 2026-12-14

### Changed

- The top bar now keeps all controls on one line when the window is wide, and
  wraps entire buttons or badges to the next row when it is narrow, so labels
  never break mid-word.

## [0.3.58] - 2026-12-11

### Fixed

- The start screen no longer stays on **Checking Azure login...** forever when
  a sign-in is abandoned or fails. It says it is waiting for your browser, then
  offers **Connect to Azure** again if nothing happened within two minutes.

## [0.3.57] - 2026-12-10

### Added

- A **Sign in again** button appears when Azure reports an expired token, so you
  can re-authenticate without leaving the app. The button is disabled while the
  sign-in is in progress.

## [0.3.56] - 2026-12-10

### Changed

- The **MCP** button now sets things up for you. It lists Claude Desktop,
  Claude Code, Codex and VS Code with what each one has, and **Add** or
  **Remove** connects AIS Monitor in one click, with nothing to copy into a
  config file or a terminal.

## [0.3.55] - 2026-12-10

### Added

- The **Replication** tab refreshes itself: every minute by default, or every
  30 seconds or 5 minutes, while the tab is on screen. **Auto** turns it off,
  and it pauses on its own after a failed read rather than repeating it. The
  header shows when the tab last read the monitor, next to "Last check",
  which is when the monitor itself last ran.

### Changed

- Refreshing the **Replication** tab is much lighter: it only asks for the
  monitor's checks written since the last read, instead of listing its whole
  history each time.

## [0.3.54] - 2026-12-10

### Fixed

- The "latest" download links on mayorana.ch no longer break when one
  platform fails to build in a release: such a release is published at its
  own version's links only, and "latest" keeps serving the previous complete
  release. Version 0.3.52 had left the macOS download returning an error
  until the next release.

## [0.3.53] - 2026-12-10

### Changed

- Sample payloads suggested when triggering a workflow, and the filename
  example when announcing a file, now use neutral example values
  (`com.example.event`, `ERP`, `ACME.IMPORT.…`).

## [0.3.52] - 2026-12-09

### Changed

- The **Replication** tab is no longer tied to one ERP: it shows any SQL
  Server replication whose monitor writes the row format now documented in
  the repository, so the tab can be used beyond the setup it was built for.
- Profiles get three replication settings: the monitor's table, when its
  name is not `health_replication_db`; how many minutes without a new check
  before the monitor is called silent, for monitors that run less often than
  every few minutes; and a switch to hide the Replication tab for profiles
  with no replication to watch.

## [0.3.51] - 2026-12-09

### Added

- A **Replication** tab (🔁) shows the health of the Sage X3 replication as
  its Fabric monitor last recorded it: overall status, how long ago the check
  ran, latency of each subscription against its threshold, last sync, tables
  that failed or whose row counts drift from the source, and the latest
  distribution activity. There is nothing to configure: the tab looks for the
  monitor in the Fabric workspaces you can see, takes the one matching the
  profile's environment (prd, stg, dev) and remembers it in the profile; when
  none matches, it lists what it found and you pick one. The data is read from
  the Lakehouse's OneLake files, never its SQL endpoint, and needs the Viewer
  role on the Fabric workspace. A monitor that has gone quiet is called out,
  so an old "healthy" is not mistaken for a current one.

## [0.3.50] - 2026-12-09

### Added

- Clicking a function's error count in the **Functions** tab now groups its
  failed runs by cause first: the last warning or exception each run logged,
  with numbers and ids masked so repeats of the same problem add up. Each
  cause shows how many runs failed that way, when, and the last time, and
  opens the logs of one such run. Use it to tell a function that keeps hitting
  the same wall apart from one failing for many different reasons.

### Fixed

- Queue counts, Service Bus actions, Event Grid, Function Apps and Application
  Insights now always look in the subscription of the profile you opened. They
  used to follow whichever subscription the Azure CLI had last been switched
  to, and failed with "Resource group could not be found" when that was a
  different one. Comparing Event Grid with a profile on another subscription
  now works too.

## [0.3.49] - 2026-12-04

### Added

- **Link apps** joins other Logic Apps of the subscription to the one you
  opened, so a chain that sends to a queue in one app and is read in another
  shows as a single chain.

## [0.3.48] - 2026-11-27

### Added

- AIS Monitor can be used from Claude Desktop, Claude Code or Codex. The new
  **MCP** button, on the welcome screen and in the top bar, shows what to
  paste where. Claude can then read the connections you saved here: a Logic
  App's chains, workflows, runs and their actions, queues and dead letters,
  resource health, roles, function errors, settings drift and the month's
  cost. It only reads: starting or stopping an app, triggering a workflow,
  touching messages and changing settings stay in the window, and setting
  values are never shown to it.

## [0.3.46] - 2026-11-25

### Added

- The update banner now offers **Install & restart**. AIS Monitor downloads
  the new version, checks it against the published digest and signature,
  puts it in place of the one you are running and opens it again. Nothing is
  left in Downloads and there is no installer to click through. A copy that
  can't replace itself (for example one in a folder you can't write to)
  still gets the **Download** button, and if an install fails, the banner
  says why and lets you try again.

## [0.3.45] - 2026-10-31

### Changed

- AIS Monitor no longer requires the Visual C++ Redistributable to run on
  Windows. This change ensures the application can start on any PC without
  additional dependencies.

## [0.3.44] - 2026-10-07

### Fixed

- Home no longer keeps reporting "WorkflowNotFound" errors for a workflow that
  was deleted or renamed in Azure. AIS Monitor remembers your chains between
  launches, so a workflow that has since gone stayed in them until you clicked
  **Refresh**. Now, when Azure says a workflow no longer exists, the chains are
  rebuilt from what is deployed and the activity log lists which workflows were
  dropped.

## [0.3.43] - 2026-10-06

### Added

- AIS Monitor now shares anonymous usage statistics: whether it is installed and
  opened, its version and your operating system. It is on by default; a note at
  the bottom of the window tells you once, and nothing is sent before you have
  seen it. **Turn off** there stops it for good and deletes anything not yet
  sent. Your files, data and accounts are never part of it. It also stays off if
  `DO_NOT_TRACK`, `DISABLE_UPDATE_CHECK` or `MAYORANA_NO_TELEMETRY` is set.

## [0.3.42] - 2026-10-05

### Changed

- Packaging only — no user-visible change.

## [0.3.41] - 2026-10-01

### Added

- On Home, each queue under "Dead-letter backlog" now has a 🔗 button that
  opens it straight in Service Bus Explorer in the Azure Portal, so you can
  peek, resubmit or purge its dead letters without going through the Chains
  tab first.

## [0.3.40] - 2026-09-29

### Added

- On Home, click a workflow under "Workflows running" to follow that run live
  in the console at the bottom: its actions appear in the order they start,
  with their status, start time and how long each took, refreshed every few
  seconds until the run finishes. The console then shows how the run ended and
  stays open until you close it.

### Changed

- Run logs, including the ones under "Still failing", now list actions in the
  order they ran, with when each started and how long it took.

## [0.3.39] - 2026-09-29

### Added

- On Function Apps, each function has a **Runs** button that lists its recent
  invocations — successful and failed — with time, result, status code and
  duration. Click an invocation to see the log lines it wrote, warnings and
  errors highlighted, with a button to copy them all. Needs Application
  Insights, and follows the metrics range picker.

### Changed

- The other tabs — Functions, Health Check, Resource Health, Event Grid, App
  Settings, Variable Groups, RBAC, Observability and Diagnostics — now load in
  the background once your chains are discovered, one every few seconds, so
  they are usually ready by the time you open them instead of starting their
  scan on first click.

### Fixed

- In a chain's Workflows tab, the "also fed by" line now has a space between
  the label and each feeding workflow, instead of running the names together.

## [0.3.38] - 2026-09-28

### Fixed

- On Home, the run log under "Still failing" now disappears when its workflow
  is no longer in the list — after switching to a shorter window such as Today,
  or once the workflow recovers — instead of staying open with nothing
  selected.

## [0.3.37] - 2026-09-28

### Changed

- Packaging only — no user-visible change.

## [0.3.36] - 2026-09-25

### Changed

- Packaging only — no user-visible change.

## [0.3.35] - 2026-09-14

### Changed

- Packaging only — no user-visible change.

## [0.3.34] - 2026-09-14

### Added

- A banner at startup for occasional messages from us, such as a request for
  feedback. It is fetched once from mayorana.ch, stays until you dismiss it and
  is not shown again after that. If the notice cannot be fetched, no banner
  appears and startup is not slowed. Setting `DISABLE_UPDATE_CHECK` turns it off
  along with the update check.

## [0.3.33] - 2026-09-09

### Changed

- Packaging only — no user-visible change in the app. The notes for every
  release, with its download, are now published at
  [mayorana.ch/en/apps/ais-monitor/releases](https://mayorana.ch/en/apps/ais-monitor/releases).

## [0.3.32] - 2026-09-08

### Changed

- Dead-letter messages: handling reworked and the panel's layout with it, so a
  queue with a large dead-letter backlog stays readable and stays responsive.

## [0.3.31] - 2026-09-06

### Changed

- Internal: the services the desktop app and `ais-monitor-tui` both use moved
  into a shared `ais-monitor-core` crate, so the two editions read Azure
  through one implementation instead of two that drift.

## [0.3.30] - 2026-09-05

### Added

- Delivery summary on Event Grid subscriptions: how many events were retried
  and how many were dead-lettered, next to the subscription they belong to.

## [0.3.29] - 2026-09-03

### Changed

- CI pipeline only — no user-visible change.

## [0.3.28] - 2026-09-03

### Fixed

- The update banner spells the product name the way the product does.

## [0.3.27] - 2026-09-02

### Changed

- The update check sends a versioned User-Agent, which is what makes
  per-version adoption visible in the download logs — the number that says how
  many people are still on a build with a bug that is already fixed.

## [0.3.26] - 2026-09-02

### Added

- The update check resolves the artifact for the platform it is running on, so
  the banner offers the macOS, Windows or Linux build directly instead of the
  download page.

## [0.3.25] - 2026-08-31

### Changed

- Internal: sign-in moved behind one shared hook, so every screen that can
  start an Azure login now does it the same way.

## [0.3.24] - 2026-08-31

### Fixed

- Tenant handling on sign-in: two logins can no longer race each other, and
  the app stops opening a browser window it does not need.

## [0.3.23] - 2026-08-31

### Changed

- Internal: the wait-for-login step was extracted so the desktop app and the
  TUI share it.

## [0.3.22] - 2026-08-31

### Changed

- The Windows installer runs with the lowest privileges by default, so a
  developer can install it per-user without a UAC prompt. IT can still install
  it machine-wide with a command-line option, and the desktop shortcut lands
  in the right place either way.

## [0.3.21] - 2026-08-30

### Fixed

- A profile with its own subscription set now uses it, instead of falling back
  to whatever subscription `az` had selected.

### Added

- The new-profile form validates what you type before saving it.

## [0.3.20] - 2026-08-29

### Fixed

- The app adopts the login shell's `PATH`, so `az` and the other tools it
  shells out to are found when it is launched from Finder or the Start menu
  rather than from a terminal.

## [0.3.19] - 2026-08-29

### Changed

- Release tooling only — no user-visible change.

## [0.3.18] - 2026-08-27

### Changed

- Release safety: the pipeline refuses to tag a release with no version bump,
  and fails outright when the deploy secrets are missing rather than reporting
  success for a release nobody can download.

## [0.3.17] - 2026-08-27

### Changed

- Builds are distributed from mayorana.ch instead of GitHub Releases. Every
  release publishes a `latest.json` carrying the `sha256` of each artifact, so
  a download can be verified against a source that does not deliver it.
- Licensed under PolyForm Noncommercial 1.0.0: free for personal, educational
  and non-profit use; commercial use requires a licence.

---

Releases before 0.3.17 predate this file. Their tags remain on
[GitHub](https://github.com/Bennekrouf/ais-monitor/releases).

# 10. Site permissions

Status: Proposed · Phase 2 · Size M · Depends on: none

## Problem

There's one kind of permission per site, and no way to see or change it:

- `Grants::sites` (`src/agent/policy.rs`) is a set of origins the user let the agent "click and
  type on", kept in `agent.json` as `"sites": [...]` (`Settings::sites`, `src/agent/mod.rs`).
  A site is in it or not. The only way in is answering **Allow** to `Approval::Site`; there's
  no way out short of editing the file.
- Every site can be **read** without asking: `read_page`, `find` and `screenshot` run anywhere
  except the browser's own pages and the sign-in tab, so the content of a banking or health
  site goes to the model provider if the agent decides to look.
- There's no "never on this site", no "just this once", and no global switches (for example,
  "don't search my history").

## What others do

- **Comet** (official help): users can block specific sites and toggle separately whether the
  assistant may read history, navigate, and interact with sites. First use asks "allow this
  time only / always allow / don't allow". Enterprise admins set per-domain **Browser Control /
  Read Only / No Access**, with domain rules overriding global ones. Perplexity Computer has
  per-site Always allow / Ask / Never for up to 200 sites, and a mid-task prompt "Allow for
  this task / Always allow this site / Always allow all sites / Deny".
- **Aside** (docs): permission modes for the whole agent (Read only / Guard / Full access) and
  Deny > Ask > Allow rules per tool; Vault access per site and item. No per-site read/act
  levels are documented for browsing itself.

## Goal

- Each site has a level: **Can act**, **Read only**, **No access**, or unset (ask).
- Answers to the site question can be scoped: once, this task, always.
- Three global switches: may search history, may open sites on its own, may act on pages.
- A settings view to see, change and revoke all of it; and a quick way from a tab.

## Non-goals

- Admin-managed policies.
- Per-tool rules (Aside's Deny/Ask/Allow per tool).
- Changing what counts as sensitive (submit, pay, buy, send, delete, post, sign in), which
  still asks every time.

## What the user sees

**The site question** (today: "Let the agent click and type on github.com? Allow · Not now")
becomes:

> **Let the agent click and type on github.com?**
> **Allow** · **Only this task** · **Not now**
> ▸ More: **Never on github.com**

Allow = Can act, saved. Only this task = for this task's run only. Never = No access, saved.

**From a tab.** The tab's right-click menu gains **Agent on this site ▸** with the three levels
and "Ask" checked as today's state.

**Settings.** The panel's model menu gains **Site permissions…**, which opens a view in the
panel:

> **Sites**
> github.com — Can act ▾ · ✕
> mail.google.com — Can act ▾ · ✕
> mybank.com — No access ▾ · ✕
> **Add a site** [ example.com          ] [ No access ▾ ] Add
>
> **The agent may**
> ☑ Search my history and archive
> ☑ Open sites I didn't name
> ☑ Click and type on pages
>
> Sites not listed: the agent asks before clicking or typing, and can read them.

The levels' menu items: "Can act", "Read only", "No access". ✕ removes the entry (back to ask).

**When blocked.** A call refused by these rules shows as a failed step with the reason, e.g.
"Not allowed on mybank.com (No access)". The model is told the same, so it can explain or
work around it by asking the user.

## Design

### Levels

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Read, click and type (sensitive targets still ask).
    Act,
    /// Read only; clicking and typing are refused.
    Read,
    /// Nothing: not read, not opened, not acted on.
    Blocked,
}

pub struct Rule {
    /// "github.com" (also matches subdomains) or a full origin "https://app.example.com:8443".
    pub site: String,
    pub level: Level,
}

pub struct Switches {
    pub history: bool,   // search_history, search_archive (and 18's history context)
    pub navigate: bool,  // navigate/open_tab to sites the user didn't name or allow
    pub act: bool,       // click, type_text, select_option, press_key anywhere
}
```

`Grants` becomes:

```rust
pub struct Grants<'a> {
    pub rules: &'a [Rule],                    // saved, shared by all tasks
    pub task_sites: &'a BTreeSet<String>,     // "Only this task" origins
    pub switches: &'a Switches,
    pub seen: &'a HashSet<String>,            // per task (08)
    pub user_hosts: &'a HashSet<String>,      // per task (08)
}
```

`fn level_for(origin: &str, g: &Grants) -> Option<Level>` picks the most specific matching
rule: an exact origin beats a host; a longer host beats a shorter one
(`mail.google.com` over `google.com`). A host rule matches the host and its subdomains
(`host_matches`, already in `policy.rs`). No rule: `None` (ask).

### The checks

- **New `check_read(origin, g) -> Decision`**, called by `begin_page` for `Act::Read`, `Find`,
  `Screenshot` and `Wait { text }` before the script runs, and by `get_browser_state` when
  listing tabs:
  - `Blocked` → `Deny("Not allowed on {site} (No access).")`.
  - Otherwise `Run`.
  In `get_browser_state`, tabs on a blocked site are listed as `{ "id", "url": "{origin}",
  "title": "(blocked site)" }`: the model can tell a tab exists without learning its path or
  title.
- **`check_page`** (click, type, select, key) gains, before the sensitive check:
  - `!switches.act` → `Deny("The user turned off clicking and typing for the agent.")`;
  - `Blocked` → `Deny("Not allowed on {site} (No access).")`;
  - `Read` → `Deny("{site} is read only for the agent. Tell the user what to do there.")`;
  - `Act`, or the origin in `task_sites` → on to the sensitive check, then `Run`;
  - `None` → `Ask(Approval::Site)` as today.
- **`check_navigate`** gains, after the scheme checks:
  - `Blocked` (for the target's origin) → `Deny`;
  - a site the user didn't name, allow or have open (`bare`, `seen`, `allowed_site` all false)
    with `!switches.navigate` → `Deny("The user turned off opening sites they didn't name.")`
    instead of asking. With the switch on, unchanged.
  - Read-only sites can be opened and read.
- **History tools** (`search_history`, `search_archive`) with `!switches.history` → failed
  with "The user turned off history search for the agent." Results from blocked sites are
  dropped from every history, archive and bookmark search result.

`approve()` (`src/browser/agent_run.rs`) handles the new answers:

```rust
pub enum SiteAnswer { Once, Task, Always, Never }
```

`Once` runs the call without saving; `Task` adds the origin to the task's `task_sites`;
`Always` saves `Rule { site: origin, level: Act }`; `Never` saves `Blocked` and declines the
call with "The user blocked the agent on {site}.". The panel sends `{"type":"approve","id",
"answer":"once|task|always|never|no"}`; the old `yes` maps to `always`.

### Storage and migration

`agent.json`:

```json
{
  "sites": { "https://github.com": "act", "mybank.com": "blocked", "news.example": "read" },
  "switches": { "history": true, "navigate": true, "act": true }
}
```

`Settings::from_json` accepts the old array form (`"sites": ["https://github.com"]`) and turns
each entry into `act`; `to_json` always writes the object. Missing `switches` means all on
(today's behaviour). Settings saving stays in `save_settings`.

### UI

- `ui/agent.js`: the approval card's buttons; a `sites` view (`state.sitesView`) reached from
  the model menu; messages `"setSite" {site, level|null}`, `"setSwitch" {name, on}`.
  Typed sites are normalised in Rust (`policy::normalize_site`: lowercase, strip scheme for
  host rules unless a port or `http:` is given, strip path) and refused if they don't parse.
- `ui/chrome.js`: the tab menu's **Agent on this site ▸** submenu sends
  `"agentSite" {id, level}`; Rust resolves the tab's origin.
- MCP servers and connectors (12, 13) aren't sites: each gets **Off / Ask / Allow** in 12's
  **Tools and connections** screen, checked by `policy::check_mcp`. The sites view links there.
  The global **act** switch also stops tool calls that 12 classes as writes.

### macOS

No differences.

## Safety

- No access is enforced before content leaves the browser: the page script isn't even called
  for a blocked site, and titles and paths of blocked tabs aren't sent.
- Read only still lets content be read and sent to the provider; the settings text says so
  ("can read them") so the level isn't mistaken for privacy.
- Rules never loosen the fixed limits: the browser's own pages, password fields and the sign-in
  tab stay off limits whatever the level; sensitive targets still ask on Can act sites.
- Tasks can't change permissions: no tool reads or writes rules or switches.

## Testing

- Unit (`policy.rs`): rule matching (exact origin over host, longer host over shorter,
  subdomains), each level against `check_read`, `check_page`, `check_navigate`; switches;
  blocked-site redaction in the browser state; old `sites` arrays migrate to `act`.
- Unit (`agent_run.rs`): each `SiteAnswer` stores or scopes correctly; Only this task ends with
  the task.
- Headless (`tests/ui.mjs`): the four-way site question, the Sites view (add, change level,
  remove, switches), the tab menu submenu.

## Open questions

- Should Read only also ask before the first read, for people who want to see which sites get
  sent to the provider? Possibly a fourth level, "Ask before reading".
- Should the first use of a provider show the Sites view with a suggested list (banks, health,
  email set to Read only)? Helpful, but guessing categories is error-prone.
- Should rules sync with 15's credential scoping (a site the agent may sign in to)? They are
  separate in this draft.

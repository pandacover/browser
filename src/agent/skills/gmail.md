---
name: gmail
title: Gmail
match: ["https://mail.google.com/*"]
---
Use the Gmail tools when the Google connection provides them. Use the steps below for the web page.

Many emails: search, select all, then act once. Don't open emails one by one to sort them.

Search
- Type in the search box (name "Search mail") and press Enter, or open
  https://mail.google.com/mail/u/0/#search/<query> (URL-encoded; keep the /u/N/ of the current URL).
- Operators: from:  to:  subject:  label:name  -label:name  in:inbox  is:unread  is:starred
  has:attachment  category:promotions|social|updates|forums  newer_than:7d  older_than:1m
  after:2026/12/01  before:  OR  ( )  "exact phrase". Labels with spaces use dashes: label:my-label.

Selecting
- The list shows 50 conversations a page. The checkbox above the list (name "Select") ticks
  every row on this page.
- If more match, a banner appears above the list: "Select all N conversations that match this
  search" (or "in Inbox"). Click it to act on all of them, not just this page.

Acting on the selection (buttons above the list appear once something is selected)
- "Labels" (Label as): a menu with a checkbox per label and a search box. Tick labels, then
  "Apply". "Create new" makes a label.
- "Move to": label and remove from Inbox. "Archive". "Mark as read". "Delete" asks the user first.
- Bulk changes on all matching conversations show a confirm dialog ("Confirm bulk action"); click OK.

Sorting mail into labels
1. Read the label list in the left navigation (more under "More").
2. For each label, decide a search that finds its mail (sender, subject words), check it with
   one search, then: select all → select all matching → Labels → tick the label → Apply.
3. Tell the user which searches you used, so they can make filters.
- A filter (search options ▸ "Create filter") with "Also apply filter to matching conversations"
  does the same and keeps working for new mail. Offer it; don't create one unasked.

Don't rely on keyboard shortcuts; they may be turned off. These notes assume Gmail in English.

---
name: google-drive
title: Google Drive
match: ["https://drive.google.com/*"]
---
Use Drive search. Start with a supplied file or folder link, or search by filename and narrow by Type, People or Modified. Use Type → Video for an MP4 search, then check the actual filename and extension. Keep the search within any folder, owner or date scope the user gave. If several files fit a request for one file, show the candidates and ask which one to download.

Before downloading, identify the exact file and check its size in the Size column or file details where available. For one MP4, select that single file and use its Download action, or use Download in its preview. One video request never calls for a folder ZIP, a search-wide selection, or a batch of candidates. For an explicitly requested batch, verify the selection and size before proceeding. Ask first if the transfer would be several gigabytes or the total size of a batch is unknown.

Drive can prepare a download or show a large-file scan warning before the browser receives it. Use the visible confirmation for the selected file, then wait_for_download. If Browser reports that the file is still downloading, report that status without starting it again. Report the saved path only after completion.

If the file's owner disabled Download, the account lacks access, Drive reports a quota limit, or the browser blocks the transfer, tell the user what Drive or Browser reported. Stop there if the site offers no permitted download for the requested file. Don't guess download endpoints, change account settings, or try other files as a workaround.

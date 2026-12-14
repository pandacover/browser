# Browser appearance and interaction plan

## Implementation and verification · 14 December 2026

The Windows preview includes the shared controls and dialogs, per-Space editor, gallery, personal images, saved themes and materials. Existing Spaces retain their previous appearance until edited. The tab container is the layer beneath the vertical tab list. Its opacity combines with the sidebar tint.

Each browser-owned view uses the same window coordinates and focal point. New Tab displays the full bundled image. Smaller translucent surfaces use its thumbnail. The native host interpolates a 128 × 80 tinted backdrop across the gutters and rounded corners, then adds the toolbar’s grain at display scale. This preserves texture while approximating fine wallpaper detail. See [native frame rendering](../src/browser/frame_scene.rs). See [the native appearance model](../src/browser/appearance.rs), [the scene renderer](../ui/scenery.js) and [the editor](../browser-ui/AppearanceEditor.svelte).

| Check | Local result |
| --- | --- |
| Windows x64 debug build | 634 Rust tests passed, 32 ignored. A native window capture verified grain across the page gutters with the sidebar hidden. The extracted portable build passed preview, cancel, restart, local photo import, 50 Space switches, and empty and damaged session checks. |
| UI | 202 checks passed in each of Chromium and WebKit. The focused appearance checks passed again after the final changes to image loading and contrast. Svelte reported zero errors or warnings. |
| Startup | Ten fresh profiles per configuration, alternating order. Median time to the first usable New Tab frame was 980 ms plain and 977.5 ms with Reverie and Glass. Both configurations used the same development build. CDP polling limits timing precision. |
| Input and resize | With the extracted ZIP, 50 intensity changes reached the next sidebar animation frame in 7.9 ms at the 95th percentile in the extended run. During 30 seconds of simultaneous intensity changes and sidebar resizing, the 95th-percentile frame interval was 27.8 ms on both surfaces. These measurements exclude display presentation time. |
| macOS | Apple Silicon test targets passed cross-compilation checks. WebKit fixtures ran on Linux. Native Mac sign-off remains open. |

To reproduce the captures, set `BROWSER_UI_CAPTURES` to an output directory before running [the UI suite](../tests/ui.mjs). On Windows, run `node tests/browser-reliability.mjs <browser.exe> appearance empty damaged` from the repository root. Set `BROWSER_APPEARANCE_STRESS=full` for the extended run or select `appearance-startup` separately for the launch comparison. Check extracted assets with `node tests/appearance-assets.mjs <path-to-ui>`.

**Remaining release checks** include real macOS window behavior, both installers, manual system file pickers and screen readers, pixel alignment across monitors and scales, and sustained process memory during full-window resizing. The Windows import test supplies a file to the picker input through the DevTools protocol. The checks below remain the release criteria.

## Original scope

**Proposed outcome** — A new installation feels carefully composed with a plain background. Each Space can then have its own colors, scenery and translucent surfaces. A user can recognize a Space at a glance, read every control over a busy photograph and return to the default in one step.

The first review should show the exact problem that prompted this work. Open History, select 50 entries and press Delete. Review the list, the confirmation, keyboard focus and the return to the list together. Use that experience as the reference for the rest of the browser.

This plan covers the browser's own interface on Windows and macOS. Website content, website dialogs, system file pickers and native permission prompts retain their own appearance. The proposed dimensions, timing and performance targets below are starting points for measurement.

## Delivery order

| Change | Deliverable | Depends on | Review evidence |
| --- | --- | --- | --- |
| 01 | Baseline captures and shared design tokens | Existing UI | Light and dark component samples, current performance measurements |
| 02 | Shared dialogs and the History deletion flow | 01 | Before and after captures, keyboard and compact layout tests |
| 03 | Library rows and reusable controls | 02 | Four Library sections, single and bulk operations |
| 04 | Menus, feedback and browser-wide polish | 03 | Surface checklist, default theme walkthrough |
| 05 | Continuous background prototype on both platforms | 01 | Alignment captures and cost comparison while resizing |
| 06 | Per-Space appearance model, persistence and preview | 01, findings from 05 | Old-session restore, independent Spaces, cancel and save |
| 07 | Floating editor, color picker and saved themes | 04, 06 | Live preview with mouse and keyboard |
| 08 | Wallpaper gallery, local imports and suggested palettes | 05–07 | Six offline scenes and a personal image in packaged builds |
| 09 | Materials, independent opacity and transitions | 05–08 | Readability, motion and performance checks |
| 10 | Release audit and regression coverage | 01–09 | Windows and macOS sign-off, upgrade and recovery tests |

Keep changes independently reviewable. Run 05 early while refining the default UI. It answers the largest technical question without delaying the first visible improvements. Review the default experience after 04 before tuning it against scenery. Add tests with each change.

## 01 · Define the baseline and visual rules

- Capture repeatable fixtures using the fake host in [tests/ui.mjs](../tests/ui.mjs). Include the supplied History scenario, long titles, short panels, split view, stacked menus, an active agent and a fresh Space. Use synthetic names and URLs. Capture the native window separately for corners, shadows and adjacent panes.
- Extend [ui/tokens.css](../ui/tokens.css). Keep Inter, the existing font scale and the light and dark palettes. Give reusable measurements and colors names by purpose. For example, a destructive action and a window close button should be independently adjustable.
- Keep the native first paint in [src/theme.rs](../src/theme.rs) in sync with the CSS. Add a parity test comparing computed CSS with Rust-generated reference values in both modes. Keep the existing agent activity gradient recognizable regardless of Space color.
- Document examples of the states below in a development-only fixture. Use production components and styles. Avoid shipping a second set of example controls in the app.

| Role | Starting specification |
| --- | --- |
| Spacing | 4, 8, 12, 16, 20, 24, 32 and 40 px. Use the smallest gaps within a group and the largest between groups. |
| Type | 12–13 px metadata, 14 px body and controls, 17–18 px dialog titles at 100%. Express text sizes in rem. |
| Controls | Preserve the compact toolbar height. Use 32 px for compact actions and 36–38 px for standard form and dialog actions. |
| Shape | 6 px small elements, 10 px controls, 12–16 px cards, 18–20 px dialogs. Derive nested corner curves from the outer radius and inset. |
| Depth | Separate the base, selected, raised and floating surfaces with tone, a fine edge and restrained shadows. Use one owner for each shadow. |
| States | Default, hover, pressed, focus-visible, selected, mixed, disabled, busy, success, warning, error and destructive where applicable. Include selected plus focused. |
| Motion | 100–140 ms for feedback, 150–180 ms for popups, 180–240 ms for theme changes. Respect reduced motion in CSS and native transitions. |

**Exit check** — The neutral theme works without a wallpaper, text scaling remains intact, and the team can inspect each interactive state without recreating a whole browsing session.

## 02 · Make confirmations the reference component

The Library uses a content-sized dialog in [ui/settings.css](../ui/settings.css). Its width changes with the question. Space deletion and updates use a separate native popup already sized to 400 device-independent pixels. Share the content layout and allow each host to position its own dialog.

1. Extend [Modal.svelte](../browser-ui/Modal.svelte) with optional icon, heading, accessible description, flexible body and action area. Centralize presentation in a shared stylesheet loaded by Library, Settings and Command. Keep Bits UI focus management and existing close callbacks. Give explicit initial focus precedence over the first button.
2. Aim for a 400 px dialog with 16 px minimum viewport margins where possible, 24 px padding, a 36 px tinted icon tile, 16 px to the heading, 8 px to the description and 24 px to the action row. Use an 8 px button gap. At small widths or heights, reduce padding, allow wrapping or stacking and keep the actions reachable by scrolling. Avoid a fixed height.
3. Use a quiet secondary Cancel and a clearly labeled destructive button with contrast-tested red. Dim the surrounding page enough to separate it. Add restrained blur when affordable. Animate opacity and scale from 0.98 to 1 while keeping the final bounds stable. Never dim twice in a native popup.
4. Migrate [Library.svelte](../browser-ui/Library.svelte), [Settings.svelte](../browser-ui/Settings.svelte) and [SidebarDialog.svelte](../browser-ui/SidebarDialog.svelte). Keep the native popup height and reveal handshake in [command-controller.js](../browser-ui/command-controller.js). Allow update notes and errors to expand or scroll.
5. Trap focus, start destructive dialogs on Cancel, support Escape and return focus to the initiating control. If deletion removes that control, move to the next useful row or search field. Preserve selection and scroll on cancellation. Prevent duplicate submissions.

**Reference copy**

> **Delete 50 history entries?**
>
> This will remove the selected entries from your browsing history. You can’t undo this.
>
> Cancel · Delete 50 entries

| Context | Information the dialog must convey |
| --- | --- |
| History and bookmarks | Use the correct singular or plural noun and selection count. Mention the lack of undo. |
| Downloads | Say “Remove from list” and explain that the file stays on disk. Removing a record does not cancel a transfer. |
| Saved passwords | Identify the Space or Unassigned collection. Explain that the saved login is removed. Keep secrets out of the dialog. |
| Delete Space | Preserve the existing explanation of archived tabs and reassigned passwords. Handle long Space names. |
| Restart and updates | Explain saved tabs and interrupted tasks. Use a normal primary action and reserve warning treatment for consequences. |

**Exit check** — Test one and 50 entries, Escape, Enter on Cancel, repeated clicks, focus restoration, and a 200 × 245 px pane at 125% text. Assert the exact keys sent to the host. Verify the native popup stays centered without clipping or showing the last dialog for a frame.

## 03 · Finish the Library and extract shared controls

- In [ui/library.css](../ui/library.css), align checkbox, title, URL, time and action columns. Give the title priority, group secondary lines with 2–4 px gaps, soften separators and add a clear selected-row background. Let long titles wrap and truncate long URLs with a way to reveal the full value.
- Refine the existing custom checkbox. Keep a small visual mark with a larger hit area and distinguish unchecked, mixed, checked, focused and disabled states. Preserve “select page” semantics across pagination, refreshes and filters.
- Replace repeated bordered Delete buttons with a quiet, labeled trash action. Keep it visible for touch, available on keyboard focus and stable in width on hover. Give bulk selection a count and one prominent action. Keep password assignment and download actions separate.
- Share button styles for primary, secondary, quiet, icon-only and destructive variants. Standardize search fields, text inputs, switches, checkboxes, selects, segmented controls, sliders and keyboard hints as each gains a consumer. Use existing Bits UI behavior where it fits.
- Cover loading, empty, no matches, error, partial results and completion. Use a skeleton only for a noticeable wait. Avoid shifting rows during refreshes or hiding errors in disappearing messages.

**Exit check** — Repeat search, pagination, keyboard selection, bulk deletion, password assignment and download reveal at normal and narrow widths. Check that updates preserve focus, selection and scroll wherever the underlying records still exist.

## 04 · Audit every browser-owned surface

For each row, capture the common state, a constrained layout, keyboard focus and one failure or unusual state. Record the owner, screenshot and outstanding issues in the review. Fix shared causes before adding local overrides.

| Surface | Work to complete |
| --- | --- |
| Sidebar, Spaces, tabs and groups | Align favicons, labels, badges and close targets. Add subtle elevation to the active tab, legible favicon backplates when needed, and clear pinned, muted, dragged, drop-target, archived and collapsed states. Verify sidebar peek and resize. |
| Toolbars and page frames | Refine icon weight, optical alignment, hit areas, address focus glow, copy feedback, bookmark state and navigation buttons. Check both split toolbars, inactive pane, divider, gutters, rounded corners, full screen and native window controls. Preserve drag regions. |
| Context menus, dropdowns and tooltips | Align icon, label, checkmark and shortcut columns. Group destructive items, soften dividers and constrain placement to the visible area. Check arrow keys, typeahead, Escape, focus return and pointer travel. Show tooltips on focus or delayed hover without clipping at webview edges. |
| Command bar and split chooser | Group results, distinguish keyboard selection from hover, align hints and keep changing results stable. Review zero matches, long addresses and popup resizing. |
| New Tab and Settings | Refine heading, composer, shortcut tiles, section spacing, help text, validation and setting alignment. Preserve Ask/Go behavior, sidebar controls, font scaling, import and update flows. |
| Agent sidebar, dock and sheets | Apply shared surfaces to setup, transcripts, composer, menus, attachments, approvals, progress, errors and settings. Preserve agent activity indicators and make Stop, permission choices and sensitive warnings easy to locate. |
| Feedback and scrolling | Unify short notices, toasts, progress, empty-state artwork and actionable errors. Announce status without stealing focus. Reserve space for scrollbars, respect platform visibility settings and avoid content jumps on hover. |

**Exit check** — Complete a monochrome walkthrough from launch through browsing, a split, agent use, Library cleanup and restart. Flag mismatched radii, clipped rings, baseline drift, ambiguous actions, flashes and unexplained layout movement. Resolve these before judging the visual quality of the themes.

## 05 · Prove continuous backgrounds early

The sidebar, toolbars, internal pages, agent and native frame draw separately. A CSS blur inside one webview cannot be assumed to sample the others. Test a high-contrast grid and one landscape before producing the wallpaper collection.

1. Define one window-relative rectangle for the image, using a cover crop and a normalized focal point. Compute it in the host using the same coordinate system as pane layout. Give each surface its offset, scale and clip. Round shared edges once at device scale.
2. Compare two approaches in [src/win](../src/win/) and [src/mac](../src/mac/). First, paint matching crops from a common image with pre-blurred variants in the UI and native gutters. Second, test a native background layer with transparent browser-owned views where supported. Compare sharpness, seams, memory, resize cost and startup. Prefer the simplest approach that passes on both systems.
3. Test sidebar slide, hover peek, live width changes, moving between displays, both split panes, agent opening, full screen, maximization and restoring a minimized window. Keep the scene fixed when only the panes move. Inspect corners and the seam below each toolbar frame by frame.
4. Record the chosen method and measurements. A missing image or unavailable effect should fall back immediately to the resolved Space tint. If a platform fails the continuous-background test, ship the independent UI improvements and track the remaining rendering work explicitly. A wallpaper confined to New Tab does not complete this feature.

**Exit check** — The same landmark lines up across surfaces to within one device pixel. No gaps, duplicated horizons, stale Space frames or white flashes. Establish a measured memory ceiling for cached images before enabling them by default.

## 06 · Give each Space an appearance

Use [src/theme.rs](../src/theme.rs) to resolve the appearance once for both native and web UI. Keep the saved choices separate from the computed colors so a system light or dark mode change can recalculate the result.

| Saved data | Proposed representation |
| --- | --- |
| Existing Space color | Keep the current palette value as the backward-compatible fallback. Spaces without custom settings retain their current tint. |
| Optional versioned appearance | One to three color points with normalized positions, intensity and grain. Background source, focal point, zoom, dimming, blur and palette preference. Material preset and optional per-surface overrides. |
| Theme library | Named snapshots with stable IDs stored alongside the session's Spaces. Applying a theme copies its values. Later edits to one Space leave other Spaces unchanged. |
| Wallpaper references | Bundled scene ID or opaque local asset ID. Image bytes live outside session JSON. |

- Extend the runtime Space, restore and snapshot paths in [src/browser.rs](../src/browser.rs), parsing and serialization in [src/session.rs](../src/session.rs) and the existing ordered writer in [storage.rs](../src/browser/storage.rs) where needed. Reject malformed colors and unknown asset references, bound numeric values and recover per field. A bad theme must never prevent tabs from restoring.
- Keep tab and profile palettes, Arc imports and the agent's eight-color action compatible. A quick Space swatch replaces the color layer with a single color and preserves the wallpaper and materials. Update [agent undo](../src/browser/tools.rs) to restore the previous color layer, including gradients. Show the resolved accent in the Space selector.
- Derive native first-paint colors, selected tabs, menu surfaces, foregrounds, borders and focus colors together. Replace the single-color cache check in `sync_space_theme` with a per-Space appearance revision plus display mode. A blur-only or wallpaper-only change must reach every affected view. Newly opened and restored views request the latest state.
- Define typed begin, preview, apply and cancel messages in [bridge.ts](../browser-ui/bridge.ts). Bind a draft to the originating Space and editor session. Coalesce changes to one update per animation frame and discard stale responses. Keep preview out of disk writes and avoid rebuilding tab lists or resizing panes on each drag.
- Apply commits once through normal storage. Cancel, Escape, dismissal, Space switch, deletion or editor failure discard the draft. On an external edit, invalidate the old draft and show the new committed state. Restore the last committed appearance after a crash. Surface storage failures through the existing warning path.

**Exit check** — Restore old, imported, partially invalid and new sessions. Test two Spaces with the same accent and different scenery, two split toolbars, a hidden internal page, agent color undo and rapid switching during an image load. Verify that ordinary sites receive no theme messages or assets.

## 07 · Build the customization experience

Add **Customize appearance…** to the Space menu in [chrome-controller.js](../browser-ui/chrome-controller.js) and a matching entry in [Settings → Appearance](../browser-ui/Settings.svelte). Open one floating editor for the named Space. Reuse the host's popup placement and reveal behavior with an editor-specific mode. Keep the surrounding browser visible at its real brightness so the preview is accurate. Handle native file-picker focus changes without losing the draft.

- **Color** — Start with the existing swatches and an interactive color field inspired by Arc. Drag one point for a uniform tint. Add a second or third for a smooth gradient. Show the selected point, allow removing extra points, and expose numeric or hex entry plus arrow-key adjustments. Provide intensity and subtle grain sliders, individual resets and an accessible summary. Show the effect on the full browser while dragging.
- **Background** — Provide None, bundled thumbnails and Choose image. Show the active crop and suggested colors. Include the controls from 08.
- **Materials** — Show Solid, Frosted and Glass previews with the independent controls from 09. Keep advanced adjustments collapsed initially.
- **Footer and saved themes** — Keep Cancel and Apply reachable at every size. Reset Space previews the default and can itself be canceled. Allow saving a named snapshot, previewing it in another Space, renaming and deleting it. Make the impact of deleting a preset clear. Existing applied copies remain intact.

**Exit check** — Complete every operation by keyboard, mouse and a narrow layout. Switching editor sections preserves the draft. Applying survives restart. Cancel restores the exact original, including the background. Verify a continuous drag produces no disk writes.

## 08 · Curate backgrounds and support personal images

Commission, create or license six original, offline scenes. Record their source and redistribution rights. Favor quiet areas behind the New Tab composer, deliberate focal points and subtle gradients that survive wide and narrow crops.

| Scene | Art direction |
| --- | --- |
| Reverie | Pastel clouds over a lavender sky |
| Afterglow | Peach sunset reflected in still water |
| Solitude | Layers of misty pine forests and distant peaks |
| Celestial | Deep indigo sky, sparse stars and soft nebulae |
| Eden | Sunlit meadow and scattered wildflowers |
| Drift | Soft abstract forms and flowing gradients |

1. Bundle optimized full images, small thumbnails and a scene manifest with representative colors and focal points. Check image types in both hosts and confirm the Windows installer, portable build and macOS app include every asset. Load thumbnails first and decode full images only when needed.
2. Use the host file chooser for JPEG, PNG and WebP. Validate format, file size and decoded dimensions before allocating large buffers. Normalize orientation, strip metadata, downsample and store a local copy using an opaque ID. Keep paths and original images out of browser messages, logs and network requests. Restrict asset delivery to trusted UI views.
3. Stage imports until Apply or an explicit preset save. Handle canceled selection, corrupt files, large photos, missing assets and low storage. Keep the previous image until its replacement is ready. Reclaim only unreferenced copies after accounting for Spaces, presets, active drafts and recoverable backups. Never modify the user's original.
4. Support drag-to-position, keyboard positioning, zoom, blur, dimming and reset crop. Reveal the full scene on New Tab, with a readable heading, composer and tiles. Let the same image show through the surrounding frame while visiting sites. Keep text-heavy internal pages on quieter surfaces.
5. Sample a small local thumbnail to suggest dominant and complementary colors. Offer **Use image colors** with a live preview. Preserve manual choices until explicitly changed. For low-color or extreme images, offer a legible neutral palette.

**Exit check** — Browse all six scenes offline, import a rotated photograph, move the original, restart, reuse the theme in another Space and remove the first Space. Verify correct persistence, cropping, cleanup and fallback.

## 09 · Tune materials and motion

- **Solid** gives an opaque, calm surface. **Frosted** softens scenery with a stronger tint and blur. **Glass** reveals more of the scene through a lighter tint with a fine inner highlight. Start with Solid for existing installations.
- Provide separate background opacity controls for the sidebar, toolbar, tab container and agent panel. Define the tab container as the backing behind the vertical tab list. Apply its tint over the sidebar and preview the combined result. Keep the page frame coordinated with the toolbar and the selected tab distinct from both. Check this interpretation during the first visual review.
- Apply opacity to background layers only. Keep text, icons, favicons, focus rings and website pixels fully opaque. Use a protective tint where needed to maintain contrast and explain when a requested setting has been constrained. Keep critical prompts and approvals readable independently of the user's wallpaper.
- Cache grain and softened image variants. Avoid live full-window blur during pointer movement. Crossfade ready background layers when switching Spaces, with instant updates for reduced motion. Preserve the host's existing no-flicker behavior for tab swaps and sidebar slides. Never delay navigation for scenery.

**Exit check** — Exercise minimum and maximum settings over white, black, saturated and high-detail images. Verify hover, selection, focus, disabled states, warnings, command results and agent progress. Check that a transparent sidebar does not fade its contents.

## 10 · Verify and release

### Test coverage

| Layer | Checks |
| --- | --- |
| Rust | Palette derivation and contrast, invalid input, revision changes, preview isolation, session round trips, backup recovery, undo, asset lifetimes, crop math and device-scale rounding. |
| UI | Extend [tests/ui.mjs](../tests/ui.mjs) in Chromium and WebKit. Exercise pointer and keyboard flows, message counts, focus, accessible names and descriptions, reduced motion, clipping, stale replies and axe checks with dialogs open. |
| Visual regression | Capture stable light and dark examples with loaded fonts, fixed content and frozen motion. Maintain separate engine baselines. Review meaningful changes side by side. Add geometry assertions for alignment and overflow. |
| Native integration | Extend [Windows end-to-end tests](../tests/e2e.mjs) and [recovery tests](../tests/browser-reliability.mjs). Walk the packaged Windows WebView2 and macOS WebKit builds for popup ownership, file chooser, window chrome, scale changes, clipping, startup and transitions. |

Use the existing CI sequence with Node 22 and the appropriate Playwright engine installed. Run the Rust checks on the matching native target.

```sh
npm --prefix browser-ui ci
npm --prefix browser-ui run check
npm --prefix browser-ui run build
node tests/ui.mjs
cargo test --release --locked
```

Set `BROWSER_ENGINE=chromium` on Windows and `BROWSER_ENGINE=webkit` on macOS for the UI tests. Include the following in release review.

- **Accessibility** — Aim for at least 4.5:1 contrast for normal text and 3:1 for large text and essential control boundaries. Exercise keyboard-only use, screen reader announcements, forced colors where available, reduced motion and an opaque fallback for reduced transparency. Never use color alone to signal selection or danger.
- **Layout** — Cover 90%, 100%, 110% and 125% interface font scales, 100–200% display scaling, narrow and short panes, full screen, split view, docked and hidden sidebars, long labels and multilingual titles. Use representative combinations plus the worst cases from 02 and 09.
- **Performance** — On the same machines and builds, compare ten cold launches, 30 seconds of resizing and picker dragging, and 50 Space switches against 01. Track time to first usable frame, frame intervals, preview latency, process memory and installer size. Proposed targets are under 5% median startup regression, under 50 ms for the 95th percentile of input-to-preview latency, no sustained frame drops during resize and no steady memory growth after cache warm-up. Record the absolute timings alongside percentages.
- **Recovery** — Upgrade a copy of an older session, interrupt a save, restore from backup, remove an asset and restart with the editor open. Verify tabs, profiles, passwords, Spaces and existing preferences remain usable. Disable expensive rendering independently of stored preferences if a platform regresses.

### Shipping checkpoints

1. **Default interface** — Release 01–04 once the History example and browser-wide walkthrough pass in plain light and dark modes.
2. **Personalized color** — Release 06–07 with Color and saved themes after migration and preview tests. Keep unfinished editor sections hidden until functional.
3. **Scenery and materials** — Release 08–09 after the continuous background and packaged-build checks pass. Include the gallery, personal imports, palette suggestions and independent surface controls.
4. **Ongoing polish** — Repeat the relevant parts of 10 at each checkpoint. Update the README with customization, local storage and reset behavior. Require a small set of state captures and keyboard tests whenever a shared component changes.

**Definition of done** — A user can keep the refined default, build and reuse a distinctive Space, switch without flashes, and safely undo a preview or reset the appearance. The History flow remains clear and comfortable at the smallest supported layout, even over the busiest wallpaper.

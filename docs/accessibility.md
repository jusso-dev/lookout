# Accessibility

Lookout aims for WCAG 2.2 AA. This page lists what is automated and what still needs a person.

## Automated

| Check | Where |
| --- | --- |
| axe-core on every base component and every screen (loading, empty, error and populated states, plus open dialogs). Serious and critical violations fail CI. | `frontend/src/**/*.test.tsx` via `expectNoSeriousA11yViolations` |
| Text and UI contrast for every token pair in light and dark themes | `frontend/src/theme/contrast.test.ts` |
| Keyboard behaviour: buttons, switch, checkbox, select, tabs (arrows, Home, End), dialog (Escape, initial focus, focus return), error summary links, list input add and remove | `frontend/src/components/components.test.tsx` |
| Skip link is the first tab stop; focus moves to `<main>` after navigation; 404 page has a title and heading | `frontend/src/pages/__tests__/routing.test.tsx` |
| jsx-a11y (strict) lint rules | `frontend/eslint.config.js` |
| axe in a real browser on every route, light and dark themes (WCAG 2.2 A/AA tags; serious and critical fail) | `frontend/e2e/a11y.spec.ts` |
| No horizontal page scroll at 360, 768 and 1280 px and at 200 percent zoom on every route | `frontend/e2e/a11y.spec.ts` |
| Reduced motion stops skeletons and transitions; forced colours keeps badges, borders and diff markers visible and passes axe | `frontend/e2e/a11y.spec.ts` |

axe in jsdom cannot judge layout, colour, zoom or reading order, so the manual checks below still matter.

## Baseline built into the UI

- A skip link, then `header`, `nav` (labelled "Main"), `main` and `footer` landmarks.
- Each route sets the document title. Focus moves to `<main>` on client-side navigation.
- A visible 2px focus ring with offset on everything focusable. It is never removed, and `Highlight` is used in forced-colours mode.
- Every interactive target is at least 24 by 24 CSS px.
- Status chips, severities and diff lines carry text or markers, not colour alone.
- Inline field errors plus an error summary that takes focus after a failed submit.
- Toasts use live regions that exist from first paint.
- Dialogs use native `<dialog>` with `showModal()`, so the page behind is inert and Escape closes them. Focus returns to the trigger.
- Dates show relative time with the absolute local time in `title` and a `datetime` attribute.
- Animations stop or slow under `prefers-reduced-motion`.

## Manual checklist

Run this before each release, and for any PR that adds a screen or changes a component.

### Keyboard only

- [ ] Tab from the address bar: the first stop is "Skip to main content", and it jumps to the page content.
- [ ] Every action on every screen can be reached and used with Tab, Shift+Tab, Enter, Space and the arrow keys.
- [ ] Focus is always visible and never hidden behind the header, a toast or a dialog.
- [ ] Opening the delete dialog focuses Cancel. Escape closes it and focus returns to Delete.
- [ ] After a failed form submit, focus lands on the error summary, and each link moves focus to its field.
- [ ] The diff region can be focused and scrolled with the arrow keys.
- [ ] There are no keyboard traps.

### Screen reader

Use VoiceOver with Safari on macOS or iOS, and NVDA with Firefox or Chrome on Windows.

- [ ] Each page announces its title, and its first heading is a level 1 heading.
- [ ] The landmarks list shows banner, Main navigation, main and content info.
- [ ] Table headers are read with each cell. On a narrow screen the stacked rows still read as a table.
- [ ] Status chips read as "Status: failing" and severity as "Severity: high".
- [ ] Diff rows read as "Added: ...", "Removed: ..." or "Unchanged: ...".
- [ ] A success toast is announced politely; an error toast is announced straight away.
- [ ] Form fields announce their label, whether they are required, the hint and any error.
- [ ] Links to watched sites say they open in a new tab.

### Zoom, reflow and text spacing

- [ ] At 200 percent browser zoom, every screen is usable and nothing overlaps.
- [ ] At 320 CSS px wide (400 percent zoom on a 1280 px window) the page does not scroll sideways, except inside the diff region.
- [ ] With the WCAG text-spacing bookmarklet applied (line height 1.5, paragraph spacing 2, letter spacing 0.12, word spacing 0.16), no text is clipped.

### Visual

- [ ] Light and dark themes both look right, with the system setting and with the manual override.
- [ ] Windows High Contrast or forced colours: focus rings, buttons, badges and diff markers stay visible.
- [ ] With reduced motion turned on, skeletons and the route progress bar do not animate.

## Known gaps

- Playwright runs in Chromium only. Firefox and WebKit are not in CI yet.
- Automated checks emulate forced colours and zoom; Windows High Contrast themes and screen readers still need the manual pass above.

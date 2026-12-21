# Expo sample on small screens: UI/UX problems

Found by running the Expo sample (`platforms/expo/wise_sip_demo`) on an **iPhone 13 mini** simulator (375×812 pt, iOS 26.4) and
capturing every reachable screen: empty start, sign-in, account editor (with and without the keyboard), sidebar, dialer,
inspector, account menu and its submenus, outgoing / incoming / active audio and video calls, two calls; then the key screens
again in Ukrainian and Polish, in dark theme, in landscape and at the largest Dynamic Type size
(`accessibility-extra-extra-extra-large`). Each screenshot has a Maestro hierarchy dump; a script flagged elements outside the
screen, overlaps, tap targets under 44×44 pt and truncated text, and every flagged item was checked against the screenshot.
Screenshots referenced below are in [`small-screen-ui/`](small-screen-ui/) (downscaled).

The sample shows the narrow layout under 1000 pt (`src/view/layout/breakpoint.ts`), but several parts still use the macOS
window's fixed sizes (`src/design/tokens.ts`: sidebar 272, inspector 288, account sheet 660×534).

Severity: **High** — content or controls can't be reached or read; **Medium** — works, but cramped, overlapping or confusing;
**Low** — polish.

## Status

Items 1–14 and 19 are fixed on the narrow layout (under 1000 pt); items 15–18 and 20 are open. The wide three-pane layout
is unchanged: the web comparison with the macOS pictures passes, and an iPad Pro 13 simulator shows the same three panes in
both orientations ([ipad-02-call-portrait](small-screen-ui/ipad-02-call-portrait.png)). Full-width panels apply only up to
440 pt (the widest iPhone); wider narrow windows (iPhone Duo 466 pt, landscape phones, tablets in split view) keep the
272 / 288 pt sheets.

| Item | After the fix |
|---|---|
| 1. Account editor | one column: the list, then the form with a back button; Transport fills the width — [after-03-editor-form](small-screen-ui/after-03-editor-form.png) |
| 2. Keyboard | the form lifts above the keyboard and scrolls to the focused field; Done / Save sit on the keyboard — [after-04b-editor-keyboard-port](small-screen-ui/after-04b-editor-keyboard-port.png) |
| 3. Submenus | on a phone the submenu replaces the menu's rows, with a back row — [after-05-menu-language](small-screen-ui/after-05-menu-language.png) |
| 4. Large Dynamic Type | text grows up to 1.3×, keypad keys keep their size, menu rows and switches grow with the text — [after-13b-xl-sidebar](small-screen-ui/after-13b-xl-sidebar.png), [after-14-xl-menu](small-screen-ui/after-14-xl-menu.png), [after-16-xl-editor-form](small-screen-ui/after-16-xl-editor-form.png) |
| 7, 10. One call | the call card is hidden for a single call (the top pill, the centre and the control bar or the incoming screen carry it); it shows again with two calls — [m2-03-audio-call](small-screen-ui/m2-03-audio-call.png) |
| 8, 9. Video call | the pill drops the resolution chip; the self preview is about 60 % of its size — [m2-04-video-call](small-screen-ui/m2-04-video-call.png) |
| 11, 12. Panels | the sidebar and the inspector are the full window width up to 440 pt — [m2-07b-sidebar](small-screen-ui/m2-07b-sidebar.png); 272 pt on the Duo — [duo-02b-sidebar](small-screen-ui/duo-02b-sidebar.png) |
| 13. Tap targets | the top bar buttons, ⋯, Copy / Clear and the call card buttons take taps in a 44 pt area; their drawing is unchanged |
| 14. Empty start | a Sign in button under the subtitle opens the sidebar's sign-in card — [m2-01-empty-signin](small-screen-ui/m2-01-empty-signin.png) |
| 19. Dialer and keyboard | while the keyboard is up the keypad hides, so Video / Audio sit under the number — [m2-09-dialer-keyboard](small-screen-ui/m2-09-dialer-keyboard.png) |
| 5, 6. Call stage | the centre starts under the call list; the avatar shrinks, or only the name shows, when there is no room — [after-09-audio-landscape](small-screen-ui/after-09-audio-landscape.png), [after-10-two-calls](small-screen-ui/after-10-two-calls.png) |

## High

1. **Account editor is the macOS two-pane sheet squeezed into 375 pt.** The account list takes ~230 pt and the form
   ~135 pt; field labels and placeholders are cut ("Optional…", "SIP pass…", UK "Необов'…"), the CLI notice wraps one or two
   words per line (UK breaks "змінювати" as "змінюватим / уться"). The Transport segmented control has a fixed width of 200 pt
   and runs ~82 pt past the right edge, so **TCP is off screen** in every language and theme. The "Done" (×) button is
   16×16 pt. Should become one column: the list as a screen, the form pushed on top of it, full width.
   [07-account-editor](small-screen-ui/07-account-editor.png), [34-uk-editor](small-screen-ui/34-uk-editor.png)
2. **The keyboard covers the account form.** With the keyboard up only Label / User / Password remain visible; the Server and
   Port fields and the Save button are under the keyboard and the form doesn't move up (no keyboard avoidance).
   [13-editor-keyboard](small-screen-ui/13-editor-keyboard.png)
3. **Language submenu opens off screen.** The account menu opens its submenu to the left of the menu, as on macOS; on a phone
   most of it is outside the screen and only "…ька" of "Українська" is visible. Appearance has the same submenu placement.
   [31-menu-lang-offscreen](small-screen-ui/31-menu-lang-offscreen.png)
4. **Large Dynamic Type breaks every screen.** At the largest accessibility size:
   - idle stage: the title and chips grow past the bottom and the stage doesn't scroll
     ([51-xl-idle](small-screen-ui/51-xl-idle.png));
   - sidebar: "WiseSip" title overlaps the status chip, account rows show only "1.." / "1..", the source switch labels are
     cut, keypad digits and letters overlap each other and the `* 0 #` row is cut off
     ([50-xl-sidebar](small-screen-ui/50-xl-sidebar.png));
   - account menu: the status rows take the whole menu; "Manage accounts", "Appearance", "Language", "Unregister" are
     clipped to half-height and unreadable ([52-xl-menu](small-screen-ui/52-xl-menu.png));
   - account editor: the form column shows "Acc / ount", "Lau / nch"; Done and Save are cut
     ([53-xl-editor](small-screen-ui/53-xl-editor.png)).
   Needs either scrollable layouts that grow with text or `maxFontSizeMultiplier` on fixed-size controls (keypad, chips,
   menu rows), and a decision on which one per component.
5. **Landscape call screen overlaps itself.** The peer avatar sits on top of the call card, and "Audio call" is under the
   control bar. [70-landscape-call](small-screen-ui/70-landscape-call.png)

## Medium

6. **Two calls: the call list covers the avatar.** With two calls the second call card is drawn over the peer avatar.
   The stage doesn't make room for the list. [26-two-calls-active](small-screen-ui/26-two-calls-active.png)
7. **Same call shown three times.** During a call the top pill (name, time, codec), the call card (name, account, time,
   actions) and the centre (avatar, name, state) all show the same peer; on a 375 pt screen this pushes the video and the
   avatar down and caused items 5 and 6. On a phone the single-call card could be hidden (it is useful for 2+ calls).
   [21-active-audio](small-screen-ui/21-active-audio.png), [44-pl-call](small-screen-ui/44-pl-call.png)
8. **Top pill truncates in a video call.** The name becomes "1…" and the codec chip ("H.264 · 640×480") is cut at the
   right; the second chip shows only its edge. [23-active-video](small-screen-ui/23-active-video.png)
9. **Local preview covers the stage.** The "You" preview (~170×125 pt) sits over the lower part of the stage, next to
   "Waiting for video…", and right above the control bar; it can't be moved or shrunk.
   [23-active-video](small-screen-ui/23-active-video.png)
10. **Incoming call: the banner and the full screen repeat each other.** The card at the top has its own Answer / Decline
    chips (small, low contrast, Decline clipped at the right edge), while the big Decline / Audio only / Answer buttons are
    below. Two sets of actions for the same call. [24-incoming-overlay](small-screen-ui/24-incoming-overlay.png)
11. **Panels are fixed-width sheets, not phone screens.** Sidebar (272 pt) and inspector (288 pt) slide over the stage and
    leave a 90–100 pt dimmed strip with cut-off stage text ("arrive.", "Dial a", chips) behind them. In landscape the
    dialer keypad starts below the fold and has to be scrolled to. On a phone they should be full width (or a bottom sheet).
    [02-sidebar](small-screen-ui/02-sidebar.png), [04-inspector](small-screen-ui/04-inspector.png),
    [72-landscape-sidebar](small-screen-ui/72-landscape-sidebar.png)
12. **Sidebar truncates account names.** In Ukrainian the address becomes "1001@127.0...." because the "У мережі" chip is
    wider; with the account menu open the "Call from" picker and the number field are covered.
    [30-uk-sidebar](small-screen-ui/30-uk-sidebar.png), [05-account-menu](small-screen-ui/05-account-menu.png), [42-pl-menu](small-screen-ui/42-pl-menu.png)
13. **Small tap targets.** Top bar buttons (Dialer, Statistics and events) are 32×28 pt; the accounts "⋯" button 15×15;
    events Copy / Clear 13×12; the account editor's + / − 24×22; the call card chips (Hold, End, Answer, Decline) are about
    20 pt tall. Apple's minimum is 44×44 pt (hit area can be bigger than the drawing via `hitSlop`).
14. **Empty start has no visible next step.** A fresh install shows "Register with a SIP server…" with no button; the only
    way in is the small sidebar icon in the top-left corner. [10-fresh-empty](small-screen-ui/10-fresh-empty.png)

19. **The keyboard covers the dialer.** Typing a number in the sidebar raises the keyboard over the keypad and the Video /
    Audio buttons; the call can only be started from the keyboard's return key. Found while checking the fixes.

20. **iPhone Duo: the status cluster covers the account editor's top-right corner.** On the Duo's 466 pt screen the clock and
    Wi-Fi cluster at the top right (about 88×176 pt) covers the editor's close button and half of the first account's
    switch. Done at the bottom still closes the editor. Whether the safe-area insets report that cluster is not checked.
    [duo-05-editor](small-screen-ui/duo-05-editor.png)

## Low

15. **macOS copy on a phone.** The sign-in card says "Register this **Mac** as a SIP phone." on iPhone
    (`src/l10n/en.ts`, `signInSubtitle`; check uk/pl too). [11-signin-card](small-screen-ui/11-signin-card.png)
16. **Untranslated status in Polish.** The status chip stays "Online" in Polish (`registrationOnline` in `src/l10n/pl.ts`).
    [42-pl-menu](small-screen-ui/42-pl-menu.png)
17. **Account menu status rows are long.** "1001@127.0.0.1: Registered at 09:27:58 for 59 min" wraps to two lines per
    account (three in Polish), which makes the menu tall on a small screen. [42-pl-menu](small-screen-ui/42-pl-menu.png)
18. **Idle-screen chips are info that looks tappable.** "H.264 video", "G.711 audio", "Hold", "DTMF", "UDP · TCP" look like
    buttons but do nothing. [01-idle-registered](small-screen-ui/01-idle-registered.png)

## Not checked

- Smaller widths than 375 pt (iPhone SE 1st gen, 320 pt): no simulator runtime here supports it.
- Android small phones (the `Small_Phone` AVD, 360×640 dp) — the same React Native layout, not captured in this pass.
- Real devices: camera, microphone and CallKit were not part of this pass.

## Reproduce

```bash
xcrun simctl create ws-wise-sip-mini "iPhone 13 mini" <iOS 26 or 18 runtime id>   # iOS 27.1 supports only iPhone Duo
scripts/run-pbx.sh
WS_SIM_ID=wise-sip-mini scripts/run-expo-sample.sh --ios -- 'accounts=1001:test1001,1003:test1003&server=127.0.0.1&port=5070&transport=tcp&synthetic=1&auto-register=1'
```

Calls into the simulator need `transport=tcp`: over UDP the PBX sends the INVITE to an address the simulator never receives.

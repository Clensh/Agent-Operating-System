---
name: Agent OS
description: A private workstation console for inspecting machine activity, projects and jobs.
colors:
  night: "#12212f"
  dim: "#acbfce"
  mint: "#8df2ce"
  ink: "#172e3c"
  muted: "#566a78"
  green: "#086957"
  trace: "#008667"
  violet: "#6352b5"
  wash: "#e8f6f0"
  warn: "#99411b"
  line: "#dce4e5"
  input: "#c6d2d6"
  paper: "#f9fbfa"
  white: "#ffffff"
  green-hover: "#065144"
  control-hover: "#f1f5f4"
  danger: "#963334"
  danger-hover: "#7e282a"
  current-page: "#1e3d45"
  rail-hover: "#1d3445"
  memory-wash: "#f0edff"
  row-hover: "#eef4f2"
  running: "#4845b0"
  failed: "#a83231"
  focus: "#22867c"
typography:
  page-title:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "clamp(28px,2.7vw,38px)"
    fontWeight: 650
    lineHeight: 1.18
    letterSpacing: "-.025em"
  section-title:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "19px"
    fontWeight: 640
    lineHeight: 1.18
    letterSpacing: "-.025em"
  subheading:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "16px"
    fontWeight: 600
    lineHeight: 1.18
    letterSpacing: "-.025em"
  reading:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "22px"
    fontWeight: 630
    lineHeight: 1.2
    letterSpacing: "-.03em"
  body:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "15px"
    fontWeight: 400
    lineHeight: 1.5
  row-title:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "15px"
    fontWeight: 580
    lineHeight: 1.5
  control:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "14px"
    fontWeight: 550
    lineHeight: 1.5
  primary:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "14px"
    fontWeight: 600
    lineHeight: 1.5
  field:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "14px"
    fontWeight: 450
    lineHeight: 1.5
  detail:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "13px"
    fontWeight: 450
    lineHeight: 1.5
  axis:
    fontFamily: "Instrument Sans, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.5
  code:
    fontFamily: "ui-monospace, Menlo, monospace"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.65
rounded:
  count: "6px"
  control: "8px"
  message: "9px"
  reading: "10px"
  dialog: "14px"
  instrument: "15px"
spacing:
  rail: "222px"
  gutter: "clamp(24px, 4vw, 72px)"
  control-gap: "8px"
  action-gap: "10px"
  heading-gap: "18px"
  column-gap: "clamp(28px,4.2vw,72px)"
  ledger: "34px"
components:
  button-primary:
    backgroundColor: "{colors.green}"
    textColor: "{colors.white}"
    typography: "{typography.primary}"
    rounded: "{rounded.control}"
    padding: "0 15px"
  button-primary-hover:
    backgroundColor: "{colors.green-hover}"
  button-default:
    backgroundColor: "{colors.white}"
    textColor: "{colors.ink}"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 15px"
  button-default-hover:
    backgroundColor: "{colors.control-hover}"
  button-danger:
    backgroundColor: "{colors.danger}"
    textColor: "{colors.white}"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 15px"
  button-danger-hover:
    backgroundColor: "{colors.danger-hover}"
  button-text:
    textColor: "{colors.green}"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "4px 6px"
  access-code:
    backgroundColor: "{colors.white}"
    textColor: "{colors.ink}"
    typography: "{typography.field}"
    rounded: "{rounded.control}"
    padding: "0 15px"
    width: "100%"
  rail-link:
    textColor: "{colors.dim}"
    rounded: "{rounded.control}"
    padding: "0 15px"
    height: "45px"
  rail-link-current:
    backgroundColor: "{colors.current-page}"
    textColor: "{colors.mint}"
  rail-link-hover:
    backgroundColor: "{colors.rail-hover}"
    textColor: "{colors.white}"
  job-count:
    backgroundColor: "{colors.mint}"
    textColor: "{colors.night}"
    rounded: "{rounded.count}"
    padding: "1px 7px"
  instrument:
    backgroundColor: "{colors.white}"
    textColor: "{colors.ink}"
    rounded: "{rounded.instrument}"
  reading:
    textColor: "{colors.ink}"
    rounded: "{rounded.reading}"
    padding: "13px 15px"
    width: "100%"
  reading-cpu:
    backgroundColor: "{colors.wash}"
  reading-memory:
    backgroundColor: "{colors.memory-wash}"
  data-row:
    textColor: "{colors.ink}"
    padding: "14px 4px"
    width: "100%"
  data-row-hover:
    backgroundColor: "{colors.row-hover}"
  toast:
    backgroundColor: "{colors.night}"
    textColor: "{colors.white}"
    rounded: "{rounded.message}"
    padding: "12px 16px"
  dialog:
    textColor: "{colors.ink}"
    rounded: "{rounded.dialog}"
    padding: "28px"
    width: "min(440px,93vw)"
---

# Design System: Agent OS

## Overview

**Creative North Star: "A workstation with a pulse"**

The workstation shows what changed over the last minute. A single trace runs across a fine grid, with current values close enough to compare a spike with the machine's present load. Project names, branches, checks and times line up below it.

The dark rail and three mint blades identify the workspace. On a phone the mark moves beside the host name and the five destinations move within thumb reach. The same type, colors and status labels carry through sign-in, project inspection and the desktop toolbar.

**Key Characteristics**

- One measured trace with a selectable numeric legend.
- Dark blue navigation, fine dividing lines and a work surface that follows the system appearance.
- Tabular figures, explicit states and compact rows with aligned details.

## Colors

The shared palette lives in `web/console.css`. The eight-step ramps in the design preview are derived from these colors for comparison. Use the named colors above when styling the console.

### Primary

Deep green (`green`) marks the main action, links, live connections and passed checks. The CPU line uses a brighter green (`trace`). Mint (`mint`) highlights the current destination, active job count and keyboard focus against dark blue.

### Secondary

Violet (`violet`) identifies memory. The selected reading sits on `wash` for CPU or `memory-wash` for memory. Running jobs use their own indigo (`running`). Rust (`warn`) covers reconnecting, queued, stopping and cancelled states. Failed or interrupted jobs use `failed`. The confirmation to end a session uses `danger`.

**The Metric Color Rule.** Match the active trace, area fill, crosshair and legend swatch to the same metric. Keep the percentage in ink.

### Neutral

Night blue (`night`) frames navigation, the remote desktop, code output and transient messages. Soft blue-gray (`dim`) carries secondary text on dark surfaces. Use `ink` for names and values, `muted` for context, `line` for dividers and `input` for standard control outlines. `surface` separates the toolbar and performance panel from `paper`. The browser follows the client’s light or dark preference through CSS. In dark mode the surface is #162733 over #101e2a, copy is #e3edf2, secondary text is #a3b6c1 and interactive mint is #83ebc7. The graph pairs #58dfb1 with #baabff. Keep text and icon shapes legible when color alone cannot differentiate a state.

## Typography

Instrument Sans is served locally in Latin and extended Latin subsets, with variable weights from 400 to 700. The scale follows the task. Headings balance across lines, paragraphs wrap at up to 67ch and code uses the local monospace stack.

- **Page titles** use the fluid 28–38px range. The narrower sign-in column uses 25–32px.
- **Section titles** use 19px, with 18px in compact section headers at 510px and below. File headings use 16px.
- **Readings** use 22px, reducing to 18px when the legend moves below the plot. The compact disk line uses 13px.
- **Rows and controls** use 15px titles, 14px actions and 13px supporting text. Axis labels use 12px.
- **Output** uses 13px monospace with 1.65 line height. Search result excerpts use 12px.

**The Tabular Figures Rule.** Keep tabular numerals enabled on the page and form controls so successive samples hold their alignment.

## Layout

The fixed rail offsets the page. A 70px utility bar and the centered main column share a horizontal gutter. Main content spans up to 1550px including padding. Below the plot, projects and jobs divide the available width in a 0.95 to 1.05 ratio. The same split pairs lists with detail views.

| Viewport width | Adjustment |
| --- | --- |
| 761–1100px | The rail narrows to 184px and gutters to 26px. |
| Up to 1060px | The plot and legend use tighter padding. |
| Up to 990px | Actions move below the title and paired sections stack. |
| Up to 920px | The legend becomes three columns below the plot. |
| Up to 760px | Navigation moves to the bottom. The utility bar is 58px high, gutters are 19px and main content reserves 105px below. |
| Up to 570px | The plot is 144px tall. CPU and memory share a row, with disk across the next row. |
| Up to 510px | The region drops out, heading buttons grow to at least 44px high and list gaps tighten. |
| Up to 370px | The utility bar omits the sample time and heading buttons keep their text labels without icons. |

Sign-in occupies a single column up to 440px wide with at least 22px on each side. The remote desktop fills the dynamic viewport beneath a 54px toolbar.

## Elevation & Depth

Fine rules and changes of surface color separate the working areas. A translucent dark backdrop (`#0c202966`) dims the page during session confirmation. The only authored box shadow (`0 12px 36px #152b3c22`) lifts the error toast above the workspace. It sits 24px from the right and bottom edges, rising to 84px from the bottom when navigation moves there.

## Shapes

Controls and navigation links use 8px corners. Message boxes and code blocks use 9px, folder tiles and metric selectors use 10px, and the dialog and desktop preview use 14px. The performance panel has a 15px outer radius. Ledger rows meet at square edges with 1px rules.

The mark uses three slanted SVG blades. Interface icons use a 24-unit view box, a 19px default footprint and rounded 1.75-unit strokes. A secondary fill adds depth without a separate image request. Navigation uses 21px icons with slightly heavier strokes. Keep the 23px job state icons next to written labels. The connection dot is circular. Metric swatches are small rounded squares.

## Components

### Navigation and status

Five labeled destinations stay in the same order. Desktop links sit on 45px rows with 6px gaps. Hover brightens the row, and `aria-current` selects mint type on dark teal. A mint count appears by Jobs while work is active. The mobile bar uses 56px links and leaves space for the bottom safe area.

The host and connection state share the utility bar. During reconnection, show the last sample time in the notice and disable unavailable launch actions. Keep a persistent warning above the heading for maintenance or degraded service. A transient failure uses a six-second alert.

### Actions and fields

The filled action leads each task. Pair it with an outlined button on the active surface for a secondary action or use a green text action inside a section heading. Standard controls start at 41px high. Pair icons and labels with an 8px gap. Primary and danger fills darken on hover. Enabled buttons move down 1px on press. Disabled buttons use 58% opacity and a wait cursor.

Keyboard focus uses a 3px outline with a 3px offset, teal on the workspace and mint in the rail and remote toolbar. The one-time code field and Connect button are full width and at least 44px high. An invalid code returns focus to the field, changes its border to rust and displays the reason in the associated status message.

### Performance

The performance panel joins the plot to its readings with a single rule. The grid divides the percentage scale into four equal intervals and the minute into twelve five-second intervals. A 2.1px SVG stroke retains its width as the plot resizes. Its fill fades from 22% to 2% opacity. The first reveal takes 650ms and the reduced-motion setting removes animation and transitions.

CPU and memory are pressed-state buttons. Workspace disk links to System and includes a 5px progress bar. Moving a pointer or using the left and right arrow keys inspects a sample. Escape or loss of focus clears the crosshair. Missing samples break the line.

### Projects and jobs

Each row is a full-width button at least 76px high. Project rows start with a 37px amber folder icon and keep branch details below the name. Job rows start with a status icon and align the state and date at the right. Hover and a selected job share the same pale background. Truncate long names inside the flexible middle column. Allow long paths and output to wrap in detail views.

### Desktop

The preview shares its wallpaper and five SVG shortcuts with the remote workspace. Projects, Terminal, T3 Code, Firefox and the editor have distinct silhouettes. Use the same artwork for the dock and task buttons at smaller sizes. The on-demand Xfce session has a 36px top panel, a compact dark dock and high-contrast terminal colors. The active desktop keeps a compact toolbar above the display. Ending a session opens a dialog with focus on Keep running. Its copy identifies which applications close and which work continues.

## Do's and Don'ts

### Do:

- **Do** show the sample time in the reconnecting notice, including on narrow screens.
- **Do** pair each job state with a written label and an icon.
- **Do** keep the 60-second chart readable with both pointer and keyboard inspection.

### Don't:

- **Don't** bridge gaps in the trace or display a missing percentage as zero.
- **Don't** use the memory color for a running job. Each has a separate token.
- **Don't** add shadows to the chart or ledger rows. Their 1px rules already establish the boundaries.

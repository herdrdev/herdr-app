// @ts-check
import {
  View,
  div,
  svg,
  image,
  list,
  uniform_list,
  PathBuilder,
  Background,
} from "gpui-kit";
import {
  h_flex,
  v_flex,
  Button,
  Link,
  Checkbox,
  Switch,
  TextView,
  Tabs,
  Tab,
  Progress,
  ProgressTrack,
  ProgressIndicator,
  Avatar,
  AvatarImage,
  AvatarFallback,
  Pagination,
  pagination_items,
  Accordion,
  AccordionItem,
  AccordionHeader,
  AccordionPanel,
  AccordionTrigger,
  CalendarState,
  Radio,
  Toggle,
  RadioGroup,
  ToggleGroup,
  Table,
  TableHeader,
  TableBody,
  TableRow,
  TableHead,
  TableCell,
  TableCaption,
  h_resizable,
  v_resizable,
  resizable_panel,
  Collapsible,
  Popover,
  HoverCard,
  Popup,
  Select,
  Combobox,
  DatePicker,
  Scrollbar,
  v_virtual_list,
  h_virtual_list,
  ScrollHandle,
  VirtualListScrollHandle,
  InputState,
  Input,
  NumberInput,
  TextareaState,
  Textarea,
  EditorState,
  Editor,
  SliderState,
  Slider,
  SliderTrack,
  SliderIndicator,
  SliderThumb,
  OtpState,
  OtpInput,
  DockArea,
  dock_area,
  dock_content,
  set_theme,
} from "gpui-base";
import {
  fps_monitor,
  show_fps_monitor,
  hide_fps_monitor,
  fps_monitor_visible,
} from "gpui-fps";
import { Buffer } from "buffer";
import path, { join, resolve, dirname, basename } from "path";
import { URL, URLSearchParams } from "url";
import { createHash, randomBytes, randomUUID, webcrypto } from "crypto";
import { deflateSync, inflateSync, gzipSync, gunzipSync } from "zlib";
import consoleMod from "console";
import processMod, { nextTick, platform as procPlatform, arch as procArch } from "process";
import osMod, { platform as osPlatform, arch as osArch, EOL } from "os";
import {
  exec,
  hc,
  home,
  appHome,
  checking,
  readTextFile,
  writeTextFile,
  knownAgents,
  pickFolder,
  pickFiles,
  playSound,
  run,
  machines,
  spaces,
  agents,
  panes,
  setAgentOrder,
  terminals,
  terminalRows,
  focused,
  layout,
  layoutOptions,
  layouts,
  commands,
  window as herdrWindow,
  setWindowTitle,
  setBadge,
  systemNotify,
  withdrawSystemNotification,
  nextSystemNotificationClick,
  placement,
  theme as herdrTheme,
  themes,
  fonts,
  updates,
  presentUpdateNotes,
  telemetry,
  feedbackPreview,
  feedbackPasteImage,
  feedbackPickImages,
  feedbackAttachImages,
  feedbackClearImages,
  sendFeedback,
  settings,
  keys,
  openOverlay,
  closeOverlay,
  notify,
  props as herdrProps,
  shared,
  setShared,
  nextCommand,
  watchFolder,
} from "herdr";

class ChildCard extends View {
  /** @param {import("gpui-shell").Props} props */
  init(props) {
    this.label = props?.label ?? "child";
  }

  /** @param {import("gpui-shell").Props} props */
  update(props) {
    this.label = props?.label ?? this.label;
  }

  render() {
    return div().id("child-card").child(`child:${this.label}`);
  }
}

class DockPanelView extends View {
  /** @param {import("gpui-shell").Props} props */
  init(props) {
    this.name = props?.name ?? "dock-panel";
  }

  serialize() {
    return { name: this.name };
  }

  /** @param {any} data */
  deserialize(data) {
    if (data && typeof data.name === "string") {
      this.name = data.name;
    }
  }

  render() {
    return div().p(4).child(`panel:${this.name}`);
  }
}

export default class KitchenSink extends View {
  /**
   * @param {import("gpui-shell").Props} _props
   * @param {import("gpui-kit").AsyncContext} cx
   */
  init(_props, cx) {
    /** @type {string[]} */
    this.events = [];
    this.closed = false;
    this.checked = false;
    this.switched = true;
    this.activeTab = 0;
    this.selectOpen = true;
    this.comboOpen = false;
    this.dateOpen = false;
    this.popoverOpen = false;
    this.collapsibleOpen = true;
    this.accordionOpen = true;
    this.page = 2;
    this.radioValue = "a";
    this.togglePressed = false;

    // Nested retained views & focus handles
    /** @type {import("gpui-kit").Entity} */
    this.childEntity = /** @type {any} */ (cx).new(ChildCard, { label: "initial" });
    this.childEntity.set_props({ label: "updated" });
    /** @type {import("gpui-kit").Entity} */
    this.tempEntity = /** @type {any} */ (cx).new(ChildCard, { label: "temp" });
    this.tempEntity.release();

    this.keyFocus = cx.focus_handle();
    this.altFocus = cx.focus_handle();
    this.selectTriggerFocus = cx.focus_handle();
    this.selectListFocus = cx.focus_handle();
    this.comboTriggerFocus = cx.focus_handle();
    this.comboListFocus = cx.focus_handle();
    this.dateFocus = cx.focus_handle();
    this.disposableFocus = cx.focus_handle();
    this.disposableFocus.release();

    // Key bindings & context methods
    cx.bind_keys([
      { keystroke: "ctrl-k", action: "kitchen_sink::Ping", context: "KitchenSink" },
    ]);
    cx.phase();
    cx.open_url("https://example.com");
    cx.write_to_clipboard("kitchen-sink");
    cx.read_from_clipboard();

    // Retained scroll handles
    this.scrollHandle = ScrollHandle.new();
    this.vListHandle = VirtualListScrollHandle.new();
    this.vListHandle.scroll_to_item(1, "top");
    this.vListHandle.scroll_to_bottom();
    this.scrollHandle.scroll_to_item(0);

    // Retained input states
    this.input = InputState.new({ placeholder: "Type here", value: "hello" });
    this.input.set_value("hello");
    this.input.set_selected_range({ start: 5, end: 5 });
    this.input.selected_range();
    this.input.replace("!");
    this.input.replace_with_token({ id: "tok1", text: "@tok", label: "Token" });
    this.input.replace_range_with_token({ start: 0, end: 1 }, { id: "tok2", text: "@h" });
    this.input.tokens();
    this.input.content();
    this.input.set_value("seed");
    this.input.set_masked(false);
    this.input.set_loading(false);
    this.input.on("change", (_ev, cx) => {
      this.events.push(`input-change:${this.input.value()}`);
      cx.notify();
    });
    this.input.on("submit", (_ev, cx) => {
      this.events.push("input-submit");
      cx.notify();
    });
    this.input.on("focus", (_ev, cx) => {
      this.events.push("input-focus");
      cx.notify();
    });
    this.input.on("blur", (_ev, cx) => {
      this.events.push("input-blur");
      cx.notify();
    });
    this.input.on("paste_other", (_ev, cx) => {
      this.events.push("input-paste-other");
      cx.notify();
    });

    this.numberInput = InputState.new({ value: "10" });
    this.numberInput.set_step(2);
    this.numberInput.set_min(0);
    this.numberInput.set_max(100);

    this.textarea = TextareaState.new({ placeholder: "Notes", value: "line 1", rows: 3 });
    this.textarea.set_rows(3);
    this.textarea.set_auto_grow(2, 6);
    this.textarea.set_soft_wrap(true);
    this.textarea.set_selected_range({ start: 0, end: 0 });
    this.textarea.selected_range();
    this.textarea.replace("a");
    this.textarea.replace_with_token({ id: "tt1", text: "@note" });
    this.textarea.replace_range_with_token({ start: 0, end: 1 }, { id: "tt2", text: "@a" });
    this.textarea.tokens();
    this.textarea.content();
    this.textarea.set_value("line 1");
    this.textarea.value();
    this.textarea.on("change", (_ev, cx) => cx.notify());

    this.editor = EditorState.new({
      language: "javascript",
      value: "const x = 1;\n",
      line_numbers: true,
      folding: true,
      readonly: false,
      soft_wrap: false,
      tab_size: 2,
      hard_tabs: false,
      lsp: {
        hover: () => null,
        completion: () => [],
        completion_triggers: ["."],
        completion_accepted: () => {},
        definition: () => null,
        code_actions: () => [],
        perform_code_action: () => {},
        show_document: () => false,
      },
    });
    this.editor.set_tab_size(2, false);
    this.editor.set_soft_wrap(true);
    this.editor.set_selected_range({ start: 0, end: 0 });
    this.editor.selected_range();
    this.editor.replace("// ");
    this.editor.set_value("const x = 1;\n");
    this.editor.value();
    this.editor.on("change", (_ev, cx) => cx.notify());
    this.editor.on("cursor", (_ev, cx) => cx.notify());
    const word = { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } };
    this.editor.set_cursor({ line: 0, character: 0 });
    this.editor.cursor();
    this.editor.set_selection(word);
    this.editor.selection();
    this.editor.set_diagnostics([{ range: word, severity: 2, message: "unused" }]);
    this.editor.set_semantic_tokens([{ range: word, type: "keyword" }]);
    this.editor.apply_edits([{ range: word, newText: "let" }]);
    this.editor.show_completions();
    this.editor.show_code_actions();
    this.editor.go_to_definition();

    this.slider = SliderState.new({ min: 0, max: 100, step: 5, scale: "linear", value: 40 });
    this.slider.set_value(50);
    this.slider.value();
    this.slider.min_value();
    this.slider.max_value();
    this.slider.step_value();
    this.slider.on("change", (_val, cx) => cx.notify());
    this.slider.on("release", (_val, cx) => cx.notify());

    this.otp = OtpState.new(4, { value: "12", masked: false });
    this.otp.set_value("123");
    this.otp.value();
    this.otp.len();
    this.otp.is_masked();
    this.otp.set_masked(false);
    this.otp.on("change", (_ev, cx) => cx.notify());

    /** @type {import("gpui-base").CalendarStateHandle} */
    this.calendar = /** @type {any} */ (CalendarState).new();
    this.calendar.month_days();
    this.calendar.year();
    this.calendar.month();
    this.calendar.today();
    this.calendar.set_value(this.calendar.today());
    this.calendar.value();
    this.calendar.next_month();
    this.calendar.prev_month();
    this.calendar.on("change", (_date, cx) => cx.notify());

    // DockArea & panel registration
    DockArea.register_panel("ks-panel", DockPanelView);
    this.dock = DockArea.new("ks-dock", { version: 1 });
    this.dock.add_panel(/** @type {any} */ (cx).new(DockPanelView, { name: "center" }), {
      name: "ks-panel",
      placement: "center",
      closable: true,
      zoomable: true,
      visible: true,
    });
    this.dock.add_panel(/** @type {any} */ (cx).new(DockPanelView, { name: "side" }), {
      name: "ks-panel",
      placement: "left",
      size: 160,
    });
    this.dock.on("layout_changed", (cx) => cx.notify());
    this.dock.is_locked();
    this.dock.set_locked(false);
    this.dock.is_zoomed();
    this.dock.zoom_out();
    this.dock.has_dock("left");
    this.dock.is_dock_open("left");
    this.dock.dock_size("left");
    this.dock.set_dock_size("left", 150);
    this.dock.set_dock_collapsible("left", true);
    this.dock.toggle_dock("left");
    this.dock.toggle_dock("left");

    // Theme API
    const t = cx.theme();
    set_theme({
      appearance: t.appearance,
      tokens: {
        colors: t.colors,
        spacing: t.spacing,
        radius: t.radius,
        typography: { md: { size: t.typography.md.size } },
      },
    });

    // Storage APIs
    window.localStorage.setItem("ks", "1");
    window.localStorage.getItem("ks");
    window.localStorage.key(0);
    void window.localStorage.length;
    window.localStorage.removeItem("ks");
    window.localStorage.clear();
    localStorage.setItem("ks2", "2");
    window.sessionStorage.setItem("wss", "1");
    window.sessionStorage.removeItem("wss");
    sessionStorage.setItem("ss", "1");
    sessionStorage.getItem("ss");
    sessionStorage.removeItem("ss");
    sessionStorage.clear();

    // Pure Node-compat modules
    const buf = Buffer.from("kitchen-sink", "utf8");
    const allocBuf = Buffer.alloc(4);
    void buf.toString("utf8");
    void allocBuf.length;
    void path.join(join("/a", "b"), basename(dirname(resolve("/a/b/c.txt"))));
    const parsedUrl = new URL("https://example.com/?a=1");
    const urlParams = new URLSearchParams(parsedUrl.search);
    void urlParams.get("a");
    void createHash("sha256").update("ks").digest("hex");
    void randomBytes(4);
    void randomUUID();
    webcrypto.getRandomValues(new Uint8Array(4));
    void webcrypto.randomUUID();
    void inflateSync(deflateSync("hello"));
    void gunzipSync(gzipSync("hello"));
    consoleMod.debug("ks-debug");
    console.log("ks-log");
    console.info("ks-info");
    console.warn("kitchen-sink:expected-console-warn");
    console.error("kitchen-sink:expected-console-error");
    void processMod.platform;
    void procPlatform;
    void procArch;
    void process.platform;
    nextTick(() => {});
    void osMod.platform();
    void osPlatform();
    void osArch();
    void EOL;

    // Exercise all synchronous `herdr` module functions (against test stub)
    void home();
    void appHome();
    void checking();
    playSound("done");
    run("space.next");
    void machines();
    void spaces();
    void agents();
    void panes();
    setAgentOrder(["t1"]);
    void terminals();
    void terminalRows("t1", 0, 5);
    void focused();
    void layout();
    void layoutOptions();
    void layouts();
    void commands();
    void herdrWindow();
    setWindowTitle("Kitchen Sink");
    setBadge("1");
    systemNotify({ tag: "ks", title: "Kitchen Sink", body: "Loaded" });
    withdrawSystemNotification("ks");
    void placement();
    void herdrTheme();
    void themes();
    void fonts();
    void updates();
    presentUpdateNotes(["0.1.18"]);
    void telemetry();
    const preview = feedbackPreview("test", "test@example.com", 0);
    void feedbackPasteImage();
    void feedbackAttachImages(["pixel.png"]);
    feedbackClearImages();
    void settings();
    void keys();
    const overlayId = openOverlay({ mod: "kitchen-sink", kind: "dialog", width: 320, height: 240 });
    closeOverlay(overlayId);
    notify({ title: "Kitchen Sink", body: "Loaded", level: "info" });
    void herdrProps();
    setShared("ks-key", { ok: true });
    void shared("ks-key");

    // Tasks, timers & async `herdr` module functions
    const onceTimer = cx.timer.after(1, (tcx) => {
      this.events.push("timer-after");
      tcx.notify();
    });
    void onceTimer.is_done();
    const repeatingTimer = cx.timer.every(5000, () => {});
    repeatingTimer.cancel();

    this.watch = watchFolder("/fixture/project");
    this.watch.cancel();

    this.asyncTask = cx.spawn(async (acx) => {
      await acx.sleep(1);
      await exec("echo", ["ok"], { cwd: "/fixture/project", timeout: 5000 });
      await hc(["version"]);
      await readTextFile("/fixture/app/settings.json");
      await writeTextFile("/fixture/app/ks.txt", "ok", null);
      await knownAgents();
      await pickFolder({ prompt: "Pick" });
      await pickFiles({ prompt: "Pick", multiple: true });
      await feedbackPickImages();
      await sendFeedback(preview.body, []);
      await nextCommand();
      await nextSystemNotificationClick();
      await localStorage.flush();
      this.events.push("async-done");
      acx.notify(this.childEntity);
      acx.notify();
    });
  }

  /** @param {import("gpui-kit").AsyncContext} cx */
  async close(cx) {
    // Exercise dock inspection & mutation, plus retained handle focus/blur/scroll reads.
    const dumped = this.dock.dump();
    this.dock.load(dumped);
    const panels = this.dock.panels();
    if (panels.length > 0) {
      this.dock.remove_panel(panels[0].id);
    }
    this.dock.remove_dock("left");

    this.input.focus();
    this.input.blur();
    this.textarea.focus();
    this.textarea.blur();
    this.editor.focus();
    this.editor.blur();
    this.otp.focus();
    this.scrollHandle.offset();
    this.scrollHandle.content_size();
    this.scrollHandle.viewport_size();
    this.vListHandle.offset();

    this.asyncTask.cancel();
    // Let pending dock edits settle before releasing handles.
    this.closed = true;
    cx.notify();
    await cx.sleep(1);

    this.input.release();
    this.numberInput.release();
    this.textarea.release();
    this.editor.release();
    this.slider.release();
    this.otp.release();
    this.calendar.release();
    this.scrollHandle.release();
    this.vListHandle.release();
    this.dock.release();
    this.keyFocus.release();
    this.altFocus.release();
    this.selectTriggerFocus.release();
    this.selectListFocus.release();
    this.comboTriggerFocus.release();
    this.comboListFocus.release();
    this.dateFocus.release();
    this.childEntity.release();

    setShared("ks-closed", true);
  }

  render() {
    if (this.closed) {
      return div().child("closed");
    }

    // Window measurements legal during render
    void window.rem_size();
    void window.line_height();
    void window.viewport_size();
    void window.bounds();
    void window.mouse_position();
    void window.appearance();
    void window.is_window_active();
    void window.is_fullscreen();
    void window.is_maximized();
    void window.has_active_dialog();
    void window.has_active_sheet();

    // PathBuilder & Background
    const fillPath = PathBuilder.fill()
      .move_to(0, 0)
      .line_to(24, 0)
      .curve_to(24, 24, 28, 12)
      .cubic_bezier_to(0, 24, 18, 28, 6, 28)
      .arc_to(12, 12, 0, false, true, 0, 0)
      .add_polygon([[2, 2], [10, 2], [6, 10]], true)
      .close()
      .build();
    const strokePath = PathBuilder.stroke(2)
      .dash_array([4, 2])
      .move_to(0, 12)
      .line_to(24, 12)
      .build();
    const grad = Background.linear_gradient(
      90,
      Background.stop("#2563eb", 0),
      Background.stop("#7c3aed", 1),
    )
      .opacity(0.9)
      .color_space("oklab");
    const solid = Background.solid("#1e293b");
    const slash = Background.pattern_slash("#334155", 2, 6);
    const checker = Background.checkerboard("#475569", 4);
    void solid;
    void slash;
    void checker;

    const pages = pagination_items(this.page, 12, 7);

    // Top-row deterministic interactive targets for headless event simulation:
    //   x=0..120,   y=0..40   -> click / mouse / hover / drop / pinch / size_change target
    //   x=120..240, y=0..40   -> focusable key target (track_focus keyFocus)
    //   x=240..360, y=0..40   -> text Input target (input state)
    //   x=360..480, y=0..40   -> scroll wheel target
    //   x=480..600, y=0..40   -> alternate focus target (track_focus altFocus)
    //   x=600..720, y=0..40   -> checkbox click target (on_change)
    const interactiveRow = h_flex()
      .w(720)
      .h(40)
      .child(
        Button.new("ks-btn")
          .w(120)
          .h(40)
          .accessibility_label("Run kitchen sink action")
          .disabled(false)
          .tab_index(0)
          .tab_stop(true)
          .drag_paths(["/fixture/project/README.md"])
          .hover((el) => el.bg("#1e293b"))
          .active((el) => el.bg("#0f172a"))
          .focus((el) => el.border_color("#38bdf8"))
          .transition("opacity", { duration: 100, easing: "ease-out" })
          .spring("width", { response: 120, damping: 1 })
          .map((el) => el)
          .on_click((ev, cx) => {
            this.events.push(`click:count=${ev.click_count}:shift=${ev.modifiers.shift}`);
            cx.stop_propagation();
            cx.propagate();
            show_fps_monitor({ anchor: "top_right", frame_budget: 16.6 });
            void fps_monitor_visible();
            hide_fps_monitor();
            const toastId = window.push_toast({ title: "Ready", description: "Kitchen sink", level: "info", timeout: null });
            window.remove_toast(toastId);
            window.clear_toasts();
            window.open_dialog(() => div().child("dialog"), { escape_dismissable: true, backdrop_dismissable: true });
            window.close_dialog();
            window.close_all_dialogs();
            window.open_sheet(() => div().child("sheet"));
            window.open_sheet_at("left", () => div().child("left-sheet"));
            window.close_sheet();
            window.set_rem_size(window.rem_size());
            window.focus_next();
            window.focus_prev();
            window.activate_window();
            window.toggle_fullscreen();
            window.toggle_fullscreen();
            window.refresh();
            window.dispatch_action("kitchen_sink::Ping");
            cx.notify();
          })
          .on_hover((hovered, cx) => {
            this.events.push(`hover:${hovered}`);
            cx.notify();
          })
          .on_mouse_move((_ev, cx) => {
            this.events.push("mouse-move");
            cx.notify();
          })
          .on_window_mouse_move((_ev, cx) => {
            if (!this.events.includes("win-mouse-move")) {
              this.events.push("win-mouse-move");
            }
            cx.notify();
          })
          .on_mouse_down("left", (_ev, cx) => {
            this.events.push("mouse-down");
            cx.notify();
          })
          .on_mouse_up("left", (_ev, cx) => {
            this.events.push("mouse-up");
            cx.notify();
          })
          .on_window_mouse_up("left", (_ev, cx) => {
            if (!this.events.includes("win-mouse-up")) {
              this.events.push("win-mouse-up");
            }
            cx.notify();
          })
          .on_mouse_down_out((_ev, cx) => {
            this.events.push("mouse-down-out");
            cx.notify();
          })
          .on_drop((_ev, cx) => {
            this.events.push("drop");
            cx.notify();
          })
          .on_pinch((ev, cx) => {
            this.events.push(`pinch:${ev.delta}:${ev.touch_phase}`);
            cx.notify();
          })
          .child("Action"),
      )
      .child(
        div()
          .id("ks-key-box")
          .w(120)
          .h(40)
          .key_context("KitchenSink")
          .track_focus(this.keyFocus)
          .role("region")
          .aria_level(2)
          .on_click((_ev, cx) => {
            this.keyFocus.focus();
            void this.keyFocus.is_focused();
            cx.notify();
          })
          .on_key_down((ev, cx) => {
            this.events.push(`key-down:${ev.key}`);
            cx.notify();
          })
          .on_key_up((ev, cx) => {
            this.events.push(`key-up:${ev.key}`);
            cx.notify();
          })
          .on_modifiers_changed((ev, cx) => {
            this.events.push(`modifiers:shift=${ev.modifiers.shift}`);
            cx.notify();
          })
          .on_action("kitchen_sink::Ping", (_ev, cx) => {
            this.events.push("action-ping");
            cx.notify();
          })
          .child("Keys"),
      )
      .child(
        div()
          .w(120)
          .h(40)
          .child(
            Input.new(this.input)
              .size_full()
              .token((tok) => div().child(tok.token.text))
              .on_token_click((_ev, cx) => cx.notify())
              .on_token_hover((_ev, cx) => cx.notify()),
          ),
      )
      .child(
        div()
          .id("ks-scroll")
          .w(120)
          .h(40)
          .overflow_y_scroll()
          .track_scroll(this.scrollHandle)
          .on_scroll_wheel((ev, cx) => {
            this.events.push(`scroll:${ev.delta.y}`);
            cx.notify();
          })
          .children(["row-0", "row-1", "row-2", "row-3"].map((r) => div().h(20).child(r))),
      )
      .child(
        div()
          .id("ks-alt-focus")
          .w(120)
          .h(40)
          .track_focus(this.altFocus)
          .on_click((_ev, cx) => {
            this.altFocus.focus();
            cx.notify();
          })
          .child("BlurTarget"),
      )
      .child(
        Checkbox.new("ks-check")
          .w(120)
          .h(40)
          .checked(this.checked)
          .indeterminate(false)
          .on_change((/** @type {boolean} */ v, cx) => {
            this.checked = v;
            this.events.push(`check:${v}`);
            cx.notify();
          })
          .child("Check"),
      );

    // Dedicated named scroll containers (one per Scrollbar target id so frame 1 layout populates each handle)
    const pairedScrollArea = h_flex()
      .gap(4)
      .child(
        v_flex()
          .relative()
          .w(50)
          .h(32)
          .child(
            v_flex()
              .id("ks-bar-both")
              .size_full()
              .overflow_scroll()
              .children(["a", "b", "c"].map((r) => div().w(100).h(20).child(r))),
          )
          .child(
            Scrollbar.new("ks-bar-both")
              .mode("always")
              .scroll_size(100, 60)
              .viewport_from_layout()
              .absolute()
              .inset_0(),
          ),
      )
      .child(
        v_flex()
          .relative()
          .w(50)
          .h(32)
          .child(
            h_flex()
              .id("ks-bar-h")
              .size_full()
              .overflow_x_scroll()
              .children(["x1", "x2", "x3"].map((r) => div().w(40).h(20).child(r))),
          )
          .child(Scrollbar.horizontal("ks-bar-h").absolute().inset_0()),
      )
      .child(
        v_flex()
          .relative()
          .w(50)
          .h(32)
          .child(
            v_flex()
              .id("ks-bar-v")
              .size_full()
              .overflow_y_scroll()
              .children(["y1", "y2", "y3"].map((r) => div().h(20).child(r))),
          )
          .child(Scrollbar.vertical("ks-bar-v").absolute().inset_0()),
      );

    return v_flex()
      .relative()
      .w(960)
      .h(760)
      .bg("#111827")
      .text_color("#f8fafc")
      .on_size_change((_size, cx) => {
        if (!this.events.includes("size-change")) {
          this.events.push("size-change");
          cx.notify();
        }
      })
      .child(interactiveRow)
      // Media, paths, motion, retained child view, FPS monitor, paired scrollbars & scroll variants
      .child(
        h_flex()
          .h(32)
          .gap(4)
          .child(svg("icon.svg").size(16).spin(1200))
          .child(image("pixel.png").size(16).loop("opacity", { from: 0.5, to: 1, period: 1000 }))
          .child(div().frames(["-", "\\", "|", "/"], 100))
          .child(window.paint_path(fillPath, grad).size(24))
          .child(window.paint_path(strokePath, "#38bdf8").size(24))
          .child(this.childEntity)
          .child(fps_monitor().anchor("top_right").frame_budget(16.6))
          .child(pairedScrollArea)
          .child(div().id("ks-ox").w(24).h(24).overflow_x_scroll().child("x"))
          .child(div().id("ks-osb").w(24).h(24).overflow_scrollbar().child("s"))
          .child(div().id("ks-oxsb").w(24).h(24).overflow_x_scrollbar().child("xs"))
          .child(div().id("ks-oysb").w(24).h(24).overflow_y_scrollbar().child("ys")),
      )
      // Controls: Link, Switch, Radio, Toggle, Tabs, Progress, Avatar, Pagination
      .child(
        h_flex()
          .h(40)
          .gap(4)
          .child(div().tooltip("Docs").child(Link.new("ks-link").href("https://example.com").child("Docs")))
          .child(
            Switch.new("ks-switch")
              .checked(this.switched)
              .on_change((/** @type {boolean} */ v, cx) => {
                this.switched = v;
                cx.notify();
              }),
          )
          .child(
            RadioGroup.new("ks-radios").child(
              Radio.new("ks-radio-a")
                .checked(this.radioValue === "a")
                .set_position(1, 1)
                .child("A"),
            ),
          )
          .child(
            ToggleGroup.new("ks-toggles").child(
              Toggle.new("ks-toggle-1").pressed(this.togglePressed).child("T"),
            ),
          )
          .child(
            Tabs.new("ks-tabs")
              .child(Tab.new("ks-tab-0").selected(this.activeTab === 0).child("One"))
              .child(Tab.new("ks-tab-1").selected(this.activeTab === 1).child("Two")),
          )
          .child(
            Progress.new("ks-progress")
              .value(65)
              .child(
                ProgressTrack.new()
                  .w(60)
                  .h(6)
                  .child(ProgressIndicator.new().h_full()),
              ),
          )
          .child(
            Avatar.new()
              .size(24)
              .image(/** @type {any} */ (AvatarImage).new("pixel.png"))
              .fallback(AvatarFallback.new().child("KS")),
          )
          .child(
            Pagination.new("ks-pages").children(
              pages.map((entry, idx) =>
                div().id(`pg-${idx}`).child(entry.page !== undefined ? `${entry.page}` : "..."),
              ),
            ),
          ),
      )
      // TextView (markdown + html)
      .child(
        h_flex()
          .h(40)
          .gap(4)
          .child(
            TextView.markdown("ks-md", "**bold** [link](https://example.com)")
              .selectable(true)
              .scrollable(false)
              .raw_html(false)
              .highlight_range(0, 8, "#334155")
              .on_link_click((_url, cx) => cx.notify())
              .on_selection_change((_sel, cx) => cx.notify()),
          )
          .child(TextView.html("ks-html", "<span>html</span>").scrollable(false)),
      )
      // Accordion, Collapsible, Popover, HoverCard, Select, Combobox, DatePicker
      .child(
        h_flex()
          .h(48)
          .gap(4)
          .child(
            Accordion.new("ks-acc").child(
              AccordionItem.new()
                .open(this.accordionOpen)
                .header(
                  /** @type {any} */ (AccordionHeader).new(
                    AccordionTrigger.new("ks-acc-t")
                      .on_change((/** @type {boolean} */ open, cx) => {
                        this.accordionOpen = open;
                        cx.notify();
                      })
                      .child("Header"),
                  ),
                )
                .panel(AccordionPanel.new().keep_mounted(true).child("Panel")),
            ),
          )
          .child(
            Collapsible.new()
              .open(this.collapsibleOpen)
              .default_open(true)
              .content(div().child("Expanded")),
          )
          .child(
            Popover.new("ks-pop")
              .open(this.popoverOpen)
              .mouse_button("left")
              .overlay_closable(true)
              .on_open_change((/** @type {boolean} */ open, cx) => {
                this.popoverOpen = open;
                cx.notify();
              })
              .trigger(div().id("ks-pop-t").child("Pop"))
              .content(div().child("PopBody")),
          )
          .child(
            HoverCard.new("ks-hc")
              .open_delay(100)
              .close_delay(100)
              .trigger(div().id("ks-hc-t").child("Hover"))
              .content(div().child("Card")),
          )
          .child(
            Select.new("ks-select")
              .open(this.selectOpen)
              .track_focus(this.selectTriggerFocus)
              .content_focus_handle(this.selectListFocus)
              .on_open_change((/** @type {boolean} */ open, cx) => {
                this.selectOpen = open;
                cx.notify();
              })
              .child(
                Popup.new("ks-select-pop", div().id("ks-sel-t").child("Select")).when(
                  this.selectOpen,
                  (el) =>
                    el.content(
                      div().role("list_box_option").aria_selected(true).aria_active_descendant().child("Option 1"),
                    ),
                ),
              ),
          )
          .child(
            Combobox.new("ks-combo")
              .open(this.comboOpen)
              .track_focus(this.comboTriggerFocus)
              .content_focus_handle(this.comboListFocus)
              .on_open_change((/** @type {boolean} */ open, cx) => {
                this.comboOpen = open;
                cx.notify();
              })
              .child(div().child("Combo")),
          )
          .child(
            DatePicker.new("ks-date", this.dateFocus)
              .open(this.dateOpen)
              .on_open_change((/** @type {boolean} */ open, cx) => {
                this.dateOpen = open;
                cx.notify();
              })
              .child(div().child("Date")),
          ),
      )
      // Table
      .child(
        Table.new("ks-table")
          .h(64)
          .row_count(2)
          .column_count(1)
          .child(TableCaption.new("ks-cap").child("Summary"))
          .child(
            TableHeader.new("ks-th").child(
              TableRow.new("ks-thr", 1).child(TableHead.new("ks-thc", 1).child("Col")),
            ),
          )
          .child(
            TableBody.new("ks-tb").child(
              TableRow.new("ks-tbr", 2).child(TableCell.new("ks-tbc", 1).child("Val")),
            ),
          ),
      )
      // Inputs: NumberInput, Textarea, Editor, Slider, OtpInput
      .child(
        h_flex()
          .h(80)
          .gap(4)
          .child(
            NumberInput.new(this.numberInput)
              .w(120)
              .h(32)
              .controls_right()
              .input(h_flex().flex_1())
              .decrement_button(div().w(20).h(20).child("-"))
              .increment_button(div().w(20).h(20).child("+"))
              .on_step((_dir, cx) => cx.notify()),
          )
          .child(Textarea.new(this.textarea).w(140).h(60))
          .child(Editor.new(this.editor).w(160).h(60))
          .child(
            Slider.new(this.slider)
              .axis("horizontal")
              .w(120)
              .child(
                SliderTrack.new(this.slider)
                  .flex()
                  .items_center()
                  .w_full()
                  .h(20)
                  .child(
                    SliderIndicator.new(this.slider)
                      .relative()
                      .w_full()
                      .h(6)
                      .bg("#334155")
                      .range_style((fill) => fill.bg("#2563eb"))
                      .child(SliderThumb.new(this.slider).id("ks-thumb").start(false).size(12).bg("#38bdf8")),
                  ),
              ),
          )
          .child(
            OtpInput.new(this.otp)
              .flex()
              .gap(4)
              .cell_style((cell) => cell.size(20).border_1().border_color("#334155"))
              .cell_active_style((cell) => cell.border_color("#38bdf8"))
              .caret_style((caret) => caret.w(1).h(12).bg("#f8fafc")),
          ),
      )
      // Resizable panels (horizontal & vertical)
      .child(
        h_resizable("ks-hres")
          .h(60)
          .on_resize((_sizes, cx) => cx.notify())
          .child(resizable_panel().size_range(40, 400).child(div().child("Left")))
          .child(
            resizable_panel().child(
              v_resizable("ks-vres")
                .size_full()
                .child(resizable_panel().child(div().child("Top")))
                .child(resizable_panel().child(div().child("Bottom"))),
            ),
          ),
      )
      // Lists: list, uniform_list, v_virtual_list, h_virtual_list
      .child(
        h_flex()
          .h(60)
          .gap(4)
          .child(
            list("ks-list", 3, (i) => `l-${i}`, (i) => div().h(18).child(`L${i}`))
              .w(100)
              .h(60)
              .on_item_click((_key, cx) => cx.notify())
              .on_item_secondary_click((_key, _ev, cx) => cx.notify()),
          )
          .child(
            uniform_list(
              "ks-ulist",
              3,
              (i) => `u-${i}`,
              (range) => {
                const items = [];
                for (let i = range.start; i < range.end; i++) {
                  items.push(div().h(18).child(`U${i}`));
                }
                return items;
              },
            )
              .with_item_to_measure_index(0)
              .w(100)
              .h(60),
          )
          .child(
            v_virtual_list(
              "ks-vlist",
              4,
              18,
              (i) => `v-${i}`,
              (range) => {
                const items = [];
                for (let i = range.start; i < range.end; i++) {
                  items.push(div().h(18).child(`V${i}`));
                }
                return items;
              },
            )
              .track_scroll(this.vListHandle)
              .w(100)
              .h(60),
          )
          .child(
            h_virtual_list(
              "ks-hlist",
              4,
              40,
              (i) => `h-${i}`,
              (range) => {
                const items = [];
                for (let i = range.start; i < range.end; i++) {
                  items.push(div().w(40).h(20).child(`H${i}`));
                }
                return items;
              },
            )
              .w(160)
              .h(60),
          ),
      )
      // Dialog confirm/dismiss handler wiring & DockArea (with dock chrome commands)
      .child(
        div()
          .id("ks-confirm-wire")
          .h(16)
          .on_confirm((_ev, cx) => cx.notify())
          .on_dismiss((_ev, cx) => cx.notify())
          .child(`events:${this.events.join(",")}`),
      )
      .child(
        dock_area(this.dock)
          .w(400)
          .h(120)
          .tab_bar((group) =>
            h_flex()
              .h(20)
              .drop_tab(group)
              .children(
                group.tabs.map((tab, idx) =>
                  h_flex()
                    .child(div().select_tab(group, idx).drag_tab(group, idx).child(tab.name))
                    .child(div().close_panel(group, tab.id).child("x")),
                ),
              )
              .child(div().toggle_zoom(group).child("z")),
          )
          .empty_group(() => div().child("empty"))
          .drop_indicator(() => div().bg("#38bdf8"))
          .dock((dock) =>
            v_flex()
              .size_full()
              .child(div().toggle_dock(dock).child("toggle"))
              .child(div().resize_dock(dock).h(2))
              .child(dock_content()),
          ),
      );
  }
}

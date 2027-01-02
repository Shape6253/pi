// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
package dev.peanuts.controls;

import android.app.Activity;
import android.app.AlertDialog;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.SeekBar;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.function.IntConsumer;

import dev.peanuts.controls.KitControlsModel.BindKind;
import dev.peanuts.controls.KitControlsModel.ChoiceOption;
import dev.peanuts.controls.KitControlsModel.Control;
import dev.peanuts.controls.KitControlsModel.DeviceFacts;
import dev.peanuts.controls.KitControlsModel.Group;
import dev.peanuts.controls.KitControlsModel.Kind;
import dev.peanuts.controls.KitControlsModel.PresetOption;
import dev.peanuts.controls.KitControlsModel.ResolvedControl;
import dev.peanuts.controls.KitControlsModel.ResolvedState;
import dev.peanuts.controls.KitControlsModel.SliderFormat;
import dev.peanuts.controls.KitControlsModel.SliderValueType;
import dev.peanuts.controls.KitControlsModel.Source;
import dev.peanuts.controls.KitControlsModel.Value;
import dev.peanuts.ingame.Cards;
import dev.peanuts.ingame.Pop;
import dev.peanuts.ingame.Row;
import dev.peanuts.ui.Sheet;

/**
 * Shared renderer for declarative kit controls ({@link KitControlsModel}) in both
 * {@code GameSettings} and {@code SidePanel} (in-game Performance tab).
 * Emits zero views, listeners, or ticks when a game has no {@code [[controls]]}.
 */
public final class KitControlsRenderer {
    public static final String SECTION_TITLE = "Game tuning";
    public static final String RESET_ACTION_LABEL = "Reset to recommended";
    private static final int INLINE_OPTION_LIMIT = 5;
    private static final int ROW_ID_BASE = 0x650000;

    private KitControlsRenderer() {}

    /** Supplies the loaded kit control session for a title ID; returns null when a game has none. */
    public interface Provider {
        Session forGame(String titleId);
    }

    /** Receives live atomic updates and override persistence notifications. */
    public interface Callback {
        void onChanged(Control control, Value value);
        void onReset(Control control);
        void onResetRecommended(int clearedCount);
    }

    /** Minimal adapter over {@code GameSettings} row styling without widening internal helpers. */
    public interface SettingsHost {
        void addToggle(String emoji, String title, boolean checked, String valueLine,
                       String tag, boolean tagWarn, String note, String status, boolean locked,
                       ToggleListener listener);
        void addRow(String emoji, String title, String valueLine,
                    String tag, boolean tagWarn, String note, String status, boolean locked,
                    Runnable onTap);
        void addBadge(String text);
        void addResetAction(String label, Runnable onTap);
        AlertDialog showDialog(String title, View content, Runnable onCancel);
    }

    public interface ToggleListener {
        void onToggle(boolean checked);
    }

    /** Per-game binding state resolved against current device facts and environment overrides. */
    public static final class Session {
        public final KitControlsModel model;
        public final DeviceFacts facts;
        public final Map<String, Value> globalDefaults;
        public final Map<String, Value> coreDefaults;
        public final Map<String, String> envOverrides;
        public final Callback callback;

        public Session(
            KitControlsModel model,
            DeviceFacts facts,
            Map<String, Value> globalDefaults,
            Map<String, Value> coreDefaults,
            Map<String, String> envOverrides,
            Callback callback
        ) {
            this.model = model;
            this.facts = facts;
            this.globalDefaults = globalDefaults == null ? Collections.emptyMap() : globalDefaults;
            this.coreDefaults = coreDefaults == null ? Collections.emptyMap() : coreDefaults;
            this.envOverrides = envOverrides == null ? Collections.emptyMap() : envOverrides;
            this.callback = callback;
        }

        public ResolvedState resolve() {
            return model.resolve(facts, globalDefaults, coreDefaults, envOverrides);
        }
    }

    /** Survives {@code SidePanel.restyle()} rebuilds so the live FPS delta persists across edits. */
    public static final class LiveState {
        String lastEditedId;
        String lastShownDelta = "";

        public void clear() {
            lastEditedId = null;
            lastShownDelta = "";
        }
    }

    /** Handle held by {@code SidePanel} for 2 Hz FPS feedback refresh, sibling sync, and X-button reset. */
    public static final class InGameHandle {
        private final Session session;
        private final LiveState liveState;
        private final Map<View, String> rowIds;
        private final Map<String, Row> rowsById;
        private final IntConsumer onRebuild;
        private final java.util.function.Supplier<Float> fpsSupplier;

        InGameHandle(Session session, LiveState liveState, Map<View, String> rowIds, Map<String, Row> rowsById,
                     IntConsumer onRebuild, java.util.function.Supplier<Float> fpsSupplier) {
            this.session = session;
            this.liveState = liveState;
            this.rowIds = rowIds;
            this.rowsById = rowsById;
            this.onRebuild = onRebuild;
            this.fpsSupplier = fpsSupplier;
        }

        public boolean isEmpty() { return rowsById.isEmpty(); }

        void noteLiveEdit(String controlId) {
            if (!controlId.equals(liveState.lastEditedId)) {
                liveState.lastEditedId = controlId;
                liveState.lastShownDelta = "";
            }
        }

        /** Updates all mounted row subtitles, help lines, and preset labels in place after an edit. */
        void syncAll(float fps) {
            if (rowsById.isEmpty()) return;
            ResolvedState state = session.resolve();
            String delta = liveFpsLine(fps);
            if (liveState.lastEditedId != null) liveState.lastShownDelta = delta;
            for (ResolvedControl rc : state.controls) {
                Row row = rowsById.get(rc.control.id);
                if (row == null) continue;
                String rowDelta = (!rc.restartRequired && rc.source != Source.ENV_LOCKED
                    && rc.control.id.equals(liveState.lastEditedId)) ? delta : null;
                row.sub(subtitle(rc, rowDelta));
                row.help(helpText(rc));
                if (rc.control.kind == Kind.PRESET) {
                    row.value(valueLabel(rc.control, rc, session.model, state));
                }
            }
        }

        /** Updates the live FPS delta subtitle on the most recently edited live control. */
        public void refresh(float fps) {
            if (liveState.lastEditedId == null || rowsById.isEmpty()) return;
            Row row = rowsById.get(liveState.lastEditedId);
            if (row == null) return;
            ResolvedControl rc = session.resolve().get(liveState.lastEditedId);
            if (rc == null || rc.restartRequired || rc.source == Source.ENV_LOCKED) return;
            String delta = liveFpsLine(fps);
            if (delta.equals(liveState.lastShownDelta)) return;
            liveState.lastShownDelta = delta;
            row.sub(subtitle(rc, delta));
        }

        /** Handles controller X reset for the currently focused kit-control row. */
        public boolean resetFocused(View focused) {
            if (focused == null) return false;
            String id = rowIds.get(focused);
            if (id == null) return false;
            ResolvedState state = session.resolve();
            ResolvedControl rc = state.get(id);
            if (rc == null || rc.isLocked()) return false;
            List<Control> clearedControls = new ArrayList<>();
            if (rc.control.kind == Kind.PRESET) {
                Set<String> memberIds = new LinkedHashSet<>();
                for (PresetOption opt : rc.control.presetOptions) {
                    memberIds.addAll(opt.sets.keySet());
                }
                for (String memberId : memberIds) {
                    if (session.model.resetControl(memberId)) {
                        ResolvedControl mrc = state.get(memberId);
                        if (mrc != null) clearedControls.add(mrc.control);
                        if (memberId.equals(liveState.lastEditedId)) liveState.clear();
                    }
                }
            } else if (session.model.resetControl(id)) {
                clearedControls.add(rc.control);
                if (id.equals(liveState.lastEditedId)) liveState.clear();
            }
            if (clearedControls.isEmpty()) return false;
            if (session.callback != null) {
                for (Control cleared : clearedControls) session.callback.onReset(cleared);
            }
            if (onRebuild != null) onRebuild.accept(rowId(id));
            return true;
        }
    }

    private static volatile Provider provider = titleId -> null;

    public static void setProvider(Provider next) {
        provider = next == null ? (titleId -> null) : next;
    }

    public static Session sessionFor(String titleId) {
        if (titleId == null || titleId.isEmpty()) return null;
        Session s = provider.forGame(titleId);
        if (s == null || s.model == null || s.model.controls().isEmpty()) return null;
        return s;
    }

    public static boolean hasControls(String titleId) {
        return sessionFor(titleId) != null;
    }

    // ---- Shared formatting & slider math (pure, no Android runtime needed) ----

    public static String trustLabel(int trustTier) {
        if (trustTier == 0) return "Official";
        if (trustTier == 1) return "Creator";
        return "Local";
    }

    public static String emojiForGroup(Group group) {
        if (group == null) return "\uD83C\uDF9A\uFE0F";
        switch (group) {
            case PERFORMANCE: return "\u26A1";
            case PICTURE: return "\uD83D\uDDBC\uFE0F";
            case SPEED: return "\u23F1\uFE0F";
            case ADVANCED: return "\uD83E\uDDEA";
            default: return "\uD83C\uDF9A\uFE0F";
        }
    }

    public static String iconForKind(Kind kind) {
        if (kind == Kind.SLIDER) return "sharpness";
        if (kind == Kind.CHOICE || kind == Kind.PRESET) return "layers";
        return "settings";
    }

    public static int sliderStepCount(Control c) {
        double raw = (c.max - c.min) / c.step;
        return Math.max(1, Math.min(KitControlsModel.MAX_SLIDER_STEPS, (int) Math.round(raw)));
    }

    public static int sliderValueToIndex(Control c, Value v) {
        int steps = sliderStepCount(c);
        double d = v == null ? c.min : v.asDouble();
        int idx = (int) Math.round((d - c.min) / c.step);
        return Math.max(0, Math.min(steps, idx));
    }

    public static Value sliderIndexToValue(Control c, int index) {
        int steps = sliderStepCount(c);
        int clamped = Math.max(0, Math.min(steps, index));
        double raw = c.min + clamped * c.step;
        if (raw < c.min) raw = c.min;
        if (raw > c.max) raw = c.max;
        if (c.sliderValueType == SliderValueType.INT) {
            return Value.ofInt(Math.round(raw));
        }
        return Value.ofFloat(raw);
    }

    public static String controlValueLabel(Control c, Value v) {
        return c.kind == Kind.SLIDER ? formatSlider(c, v) : c.optionLabel(v);
    }

    public static String formatSlider(Control c, Value v) {
        return formatSliderValue(c, v == null ? c.min : v.asDouble());
    }

    public static String formatSliderValue(Control c, double val) {
        String unit = c.unit == null ? "" : c.unit;
        SliderFormat fmt = c.format;
        if (c.sliderValueType == SliderValueType.INT && fmt != SliderFormat.DECIMAL1 && fmt != SliderFormat.DECIMAL2) {
            return Math.round(val) + unit;
        }
        if (fmt == SliderFormat.PERCENT) {
            return Math.round(val) + (unit.isEmpty() ? "%" : unit);
        }
        if (fmt == SliderFormat.DECIMAL2) {
            return String.format(Locale.ROOT, "%.2f", val) + unit;
        }
        if (fmt == SliderFormat.DECIMAL1) {
            return String.format(Locale.ROOT, "%.1f", val) + unit;
        }
        if (fmt == SliderFormat.INTEGER) {
            return Math.round(val) + unit;
        }
        return String.format(Locale.ROOT, "%.1f", val) + unit;
    }

    public static String liveFpsLine(float fps) {
        if (Float.isNaN(fps) || fps <= 0f) return "";
        return String.format(Locale.ROOT, "Applied, %.0f FPS, %.1f ms", fps, 1000f / fps);
    }

    public static String valueLabel(Control c, ResolvedControl rc, KitControlsModel model, ResolvedState state) {
        if (c.kind == Kind.PRESET) {
            String pv = model.presetDisplayValue(c.id, state);
            if (KitControlsModel.PRESET_CUSTOM.equals(pv)) return KitControlsModel.PRESET_CUSTOM;
            return c.optionLabel(Value.ofStr(pv));
        }
        if (c.kind == Kind.SLIDER) {
            return formatSlider(c, rc.effectiveValue);
        }
        return c.optionLabel(rc.effectiveValue);
    }

    public static String subtitle(ResolvedControl rc, String liveDelta) {
        if (rc.source == Source.ENV_LOCKED) return KitControlsModel.ENV_LOCKED_REASON;
        if (rc.lockedReason != null && !rc.lockedReason.isEmpty()) return rc.lockedReason;
        List<String> parts = new ArrayList<>(4);
        if (rc.restartRequired) parts.add("Restart to apply");
        if (rc.isModified()) parts.add("\u25cf Modified");
        if (rc.changedFromRecommended && rc.recommendedValue != null) {
            parts.add("Recommended: " + controlValueLabel(rc.control, rc.recommendedValue));
        }
        if (liveDelta != null && !liveDelta.isEmpty() && !rc.restartRequired) {
            parts.add(liveDelta);
        }
        return parts.isEmpty() ? null : String.join(", ", parts);
    }

    private static int rowId(String controlId) {
        return ROW_ID_BASE | (controlId.hashCode() & 0xFFFF);
    }

    private static String helpText(ResolvedControl rc) {
        Control c = rc.control;
        String base = c.description == null ? "" : c.description;
        if (rc.source == Source.ENV_LOCKED) {
            return base.isEmpty() ? KitControlsModel.ENV_LOCKED_REASON : base + " (" + KitControlsModel.ENV_LOCKED_REASON + ")";
        }
        if (rc.isModified() && !rc.isLocked()) {
            return base.isEmpty() ? "Press X to reset to recommended." : base + " (X resets.)";
        }
        return base;
    }

    // ---- GameSettings integration ----

    /** Mounts all visible kit controls into the GameSettings "Game tuning" section. */
    public static boolean mountGameSettings(Activity a, String titleId, SettingsHost host, Runnable onChanged) {
        Session session = sessionFor(titleId);
        if (session == null || host == null) return false;
        ResolvedState state = session.resolve();
        List<ResolvedControl> visible = new ArrayList<>();
        for (ResolvedControl rc : state.controls) {
            if (rc.visible) visible.add(rc);
        }
        if (visible.isEmpty()) return false;

        host.addBadge(trustLabel(session.model.trustTier()));
        boolean hasRecommendedOverride = false;

        for (ResolvedControl rc : visible) {
            Control c = rc.control;
            if (rc.changedFromRecommended && rc.isModified()) hasRecommendedOverride = true;
            String emoji = emojiForGroup(c.group);
            String tag = rc.source == Source.DEVICE_RULE ? "Recommended"
                : rc.changedFromRecommended ? "Changed"
                : rc.isModified() ? "\u25cf Modified"
                : null;
            boolean tagWarn = rc.changedFromRecommended;
            String status = rc.source == Source.ENV_LOCKED ? KitControlsModel.ENV_LOCKED_REASON
                : rc.restartRequired ? "Restart to apply"
                : rc.lockedReason;
            String note = rc.changedFromRecommended && rc.recommendedValue != null
                ? "Recommended: " + controlValueLabel(c, rc.recommendedValue)
                : c.description;
            boolean locked = rc.isLocked();

            if (c.kind == Kind.TOGGLE) {
                boolean on = rc.effectiveValue != null && rc.effectiveValue.asBool();
                host.addToggle(emoji, c.label, on, c.optionLabel(rc.effectiveValue), tag, tagWarn, note, status, locked, next -> {
                    Value v = Value.ofBool(next);
                    session.model.setOverride(c.id, v);
                    if (session.callback != null) session.callback.onChanged(c, v);
                    if (onChanged != null) onChanged.run();
                });
            } else if (c.kind == Kind.SLIDER) {
                String label = formatSlider(c, rc.effectiveValue);
                host.addRow(emoji, c.label, label, tag, tagWarn, note, status, locked, () ->
                    openSliderDialog(a, session, host, rc, onChanged));
            } else if (c.kind == Kind.CHOICE) {
                host.addRow(emoji, c.label, c.optionLabel(rc.effectiveValue), tag, tagWarn, note, status, locked, () ->
                    openChoiceDialog(a, session, host, rc, onChanged));
            } else if (c.kind == Kind.PRESET) {
                String display = valueLabel(c, rc, session.model, state);
                host.addRow(emoji, c.label, display, tag, tagWarn, note, status, locked, () ->
                    openPresetDialog(a, session, host, state, rc, onChanged));
            }
        }

        if (hasRecommendedOverride) {
            host.addResetAction(RESET_ACTION_LABEL, () -> {
                int cleared = session.model.resetAllToRecommended(session.resolve());
                if (cleared > 0 && session.callback != null) session.callback.onResetRecommended(cleared);
                if (onChanged != null) onChanged.run();
            });
        }
        return true;
    }

    private static void openSliderDialog(Activity a, Session session, SettingsHost host, ResolvedControl rc, Runnable onChanged) {
        Control c = rc.control;
        int steps = sliderStepCount(c);
        int start = sliderValueToIndex(c, rc.effectiveValue);
        Sheet.Body box = new Sheet.Body(a);
        if (c.description != null && !c.description.isEmpty()) box.text(c.description);
        TextView readout = new TextView(a);
        readout.setText(formatSliderValue(c, sliderIndexToValue(c, start).asDouble()));
        SeekBar bar = new SeekBar(a);
        bar.setMax(steps);
        bar.setProgress(start);
        boolean[] edited = {false};
        bar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int progress, boolean fromUser) {
                Value v = sliderIndexToValue(c, progress);
                readout.setText(formatSliderValue(c, v.asDouble()));
                if (fromUser) {
                    // Commit immediately so D-Pad Left/Right steps save without onStopTrackingTouch.
                    session.model.setOverride(c.id, v);
                    if (session.callback != null) session.callback.onChanged(c, v);
                    edited[0] = true;
                }
            }
            @Override public void onStartTrackingTouch(SeekBar s) {}
            @Override public void onStopTrackingTouch(SeekBar s) {}
        });
        LinearLayout wrap = new LinearLayout(a);
        wrap.setOrientation(LinearLayout.VERTICAL);
        wrap.addView(readout);
        wrap.addView(bar);
        box.add(wrap, 8);
        AlertDialog dialog = host.showDialog(c.label, box, null);
        if (dialog != null && onChanged != null) {
            dialog.setOnDismissListener(d -> { if (edited[0]) onChanged.run(); });
        }
    }

    private static void openChoiceDialog(Activity a, Session session, SettingsHost host, ResolvedControl rc, Runnable onChanged) {
        Control c = rc.control;
        Sheet.Body box = new Sheet.Body(a);
        if (c.description != null && !c.description.isEmpty()) box.text(c.description);
        RadioGroup rg = new RadioGroup(a);
        int checked = -1;
        for (int i = 0; i < c.choiceOptions.size(); i++) {
            ChoiceOption opt = c.choiceOptions.get(i);
            RadioButton rb = new RadioButton(a);
            rb.setId(i + 1);
            rb.setText(opt.description != null && !opt.description.isEmpty() ? opt.label + "\n" + opt.description : opt.label);
            rg.addView(rb);
            if (opt.value.sameOption(rc.effectiveValue)) checked = i + 1;
        }
        if (checked > 0) rg.check(checked);
        AlertDialog[] ref = new AlertDialog[1];
        rg.setOnCheckedChangeListener((g, id) -> {
            int idx = id - 1;
            if (idx < 0 || idx >= c.choiceOptions.size()) return;
            Value v = c.choiceOptions.get(idx).value;
            session.model.setOverride(c.id, v);
            if (session.callback != null) session.callback.onChanged(c, v);
            if (ref[0] != null) ref[0].dismiss();
            if (onChanged != null) onChanged.run();
        });
        box.group(rg);
        ref[0] = host.showDialog(c.label, box, null);
    }

    private static void openPresetDialog(Activity a, Session session, SettingsHost host, ResolvedState state, ResolvedControl rc, Runnable onChanged) {
        Control c = rc.control;
        String active = session.model.presetDisplayValue(c.id, state);
        Sheet.Body box = new Sheet.Body(a);
        if (c.description != null && !c.description.isEmpty()) box.text(c.description);
        RadioGroup rg = new RadioGroup(a);
        int checked = -1;
        for (int i = 0; i < c.presetOptions.size(); i++) {
            PresetOption opt = c.presetOptions.get(i);
            RadioButton rb = new RadioButton(a);
            rb.setId(i + 1);
            rb.setText(opt.description != null && !opt.description.isEmpty() ? opt.label + "\n" + opt.description : opt.label);
            rg.addView(rb);
            if (opt.value.equals(active)) checked = i + 1;
        }
        if (checked > 0) rg.check(checked);
        AlertDialog[] ref = new AlertDialog[1];
        rg.setOnCheckedChangeListener((g, id) -> {
            int idx = id - 1;
            if (idx < 0 || idx >= c.presetOptions.size()) return;
            String val = c.presetOptions.get(idx).value;
            session.model.applyPreset(c.id, val);
            if (session.callback != null) session.callback.onChanged(c, Value.ofStr(val));
            if (ref[0] != null) ref[0].dismiss();
            if (onChanged != null) onChanged.run();
        });
        box.group(rg);
        ref[0] = host.showDialog(c.label, box, null);
    }

    // ---- SidePanel / InGamePanel integration ----

    /** Mounts quick-menu kit controls into the in-game Performance tab. Returns null when empty. */
    public static InGameHandle mountInGame(Activity a, Cards k, String titleId, LiveState liveState,
                                           IntConsumer onRebuild, java.util.function.Supplier<Float> fpsSupplier) {
        Session session = sessionFor(titleId);
        if (session == null || k == null) return null;
        ResolvedState state = session.resolve();
        List<ResolvedControl> quick = state.quickMenuControls();
        if (quick.isEmpty()) return null;

        LiveState ls = liveState == null ? new LiveState() : liveState;
        java.util.function.Supplier<Float> fps = fpsSupplier == null ? () -> Float.NaN : fpsSupplier;
        Map<View, String> rowIds = new IdentityHashMap<>();
        Map<String, Row> rowsById = new HashMap<>();
        InGameHandle handle = new InGameHandle(session, ls, rowIds, rowsById, onRebuild, fps);

        k.section(SECTION_TITLE + " (" + trustLabel(session.model.trustTier()) + ")");
        for (ResolvedControl rc : quick) {
            Control c = rc.control;
            int id = rowId(c.id);
            String icon = iconForKind(c.kind);
            String help = helpText(rc);
            Row row;

            if (c.kind == Kind.TOGGLE) {
                boolean on = rc.effectiveValue != null && rc.effectiveValue.asBool();
                row = k.toggle(id, icon, c.label, help, on, next -> {
                    Value v = Value.ofBool(next);
                    session.model.setOverride(c.id, v);
                    if (session.callback != null) session.callback.onChanged(c, v);
                    if (c.apply != KitControlsModel.ApplyMode.RESTART) handle.noteLiveEdit(c.id);
                    if (onRebuild != null) onRebuild.accept(id);
                });
            } else if (c.kind == Kind.SLIDER) {
                int steps = sliderStepCount(c);
                int at = sliderValueToIndex(c, rc.effectiveValue);
                row = k.slider(id, icon, c.label, help, steps, at,
                    i -> formatSliderValue(c, sliderIndexToValue(c, i).asDouble()),
                    i -> {
                        Value v = sliderIndexToValue(c, i);
                        session.model.setOverride(c.id, v);
                        if (session.callback != null) session.callback.onChanged(c, v);
                        if (c.apply != KitControlsModel.ApplyMode.RESTART) handle.noteLiveEdit(c.id);
                        handle.syncAll(fps.get());
                    });
            } else if (c.kind == Kind.CHOICE) {
                row = mountInGameChoice(a, k, session, handle, rc, id, icon, help, onRebuild, fps);
            } else {
                row = mountInGamePreset(a, k, session, handle, state, rc, id, icon, help, onRebuild);
            }

            String rowDelta = (!rc.restartRequired && rc.source != Source.ENV_LOCKED
                && c.id.equals(ls.lastEditedId)) ? ls.lastShownDelta : null;
            row.sub(subtitle(rc, rowDelta));
            if (rc.isLocked()) row.setEnabled(false);
            rowIds.put(row, c.id);
            rowsById.put(c.id, row);
        }
        return handle;
    }

    private static Row mountInGameChoice(Activity a, Cards k, Session session, InGameHandle handle,
                                         ResolvedControl rc, int id, String icon, String help,
                                         IntConsumer onRebuild, java.util.function.Supplier<Float> fps) {
        Control c = rc.control;
        int n = c.choiceOptions.size();
        String[] names = new String[n];
        String[] notes = new String[n];
        int at = 0;
        for (int i = 0; i < n; i++) {
            ChoiceOption opt = c.choiceOptions.get(i);
            names[i] = opt.label;
            notes[i] = opt.description == null ? "" : opt.description;
            if (opt.value.sameOption(rc.effectiveValue)) at = i;
        }
        if (n <= INLINE_OPTION_LIMIT) {
            return k.notches(id, icon, c.label, help, names, at, i -> names[i], i -> {
                Value v = c.choiceOptions.get(i).value;
                session.model.setOverride(c.id, v);
                if (session.callback != null) session.callback.onChanged(c, v);
                if (c.apply != KitControlsModel.ApplyMode.RESTART) handle.noteLiveEdit(c.id);
                handle.syncAll(fps.get());
            });
        }
        final int curAt = at;
        return k.open(id, icon, c.label, help, names[at], () ->
            Pop.choose(a, icon, c.label, names, notes, curAt, picked -> {
                Value v = c.choiceOptions.get(picked).value;
                session.model.setOverride(c.id, v);
                if (session.callback != null) session.callback.onChanged(c, v);
                if (c.apply != KitControlsModel.ApplyMode.RESTART) handle.noteLiveEdit(c.id);
                if (onRebuild != null) onRebuild.accept(id);
            }));
    }

    private static Row mountInGamePreset(Activity a, Cards k, Session session, InGameHandle handle,
                                         ResolvedState state, ResolvedControl rc, int id, String icon,
                                         String help, IntConsumer onRebuild) {
        Control c = rc.control;
        String active = session.model.presetDisplayValue(c.id, state);
        boolean isCustom = KitControlsModel.PRESET_CUSTOM.equals(active);
        int n = c.presetOptions.size();
        String[] names = new String[n];
        String[] notes = new String[n];
        int at = -1;
        for (int i = 0; i < n; i++) {
            PresetOption opt = c.presetOptions.get(i);
            names[i] = opt.label;
            notes[i] = opt.description == null ? "" : opt.description;
            if (opt.value.equals(active)) at = i;
        }
        String label = isCustom ? KitControlsModel.PRESET_CUSTOM : names[Math.max(0, at)];
        if (n <= INLINE_OPTION_LIMIT && !isCustom) {
            return k.notches(id, icon, c.label, help, names, Math.max(0, at), i -> names[i], i -> {
                String val = c.presetOptions.get(i).value;
                session.model.applyPreset(c.id, val);
                if (session.callback != null) session.callback.onChanged(c, Value.ofStr(val));
                if (onRebuild != null) onRebuild.accept(id);
            });
        }
        final int curAt = at;
        return k.open(id, icon, c.label, help, label, () ->
            Pop.choose(a, icon, c.label, names, notes, curAt, picked -> {
                String val = c.presetOptions.get(picked).value;
                session.model.applyPreset(c.id, val);
                if (session.callback != null) session.callback.onChanged(c, Value.ofStr(val));
                if (onRebuild != null) onRebuild.accept(id);
            }));
    }

    /** True when the control's bind targets an atomic live key or kit param slot. */
    public static boolean isAtomicLiveBind(Control c) {
        return c != null && c.bind != null
            && (c.bind.kind == BindKind.LIVE_KEY || c.bind.kind == BindKind.KIT_PARAM);
    }
}

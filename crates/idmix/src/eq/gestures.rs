use super::*;
use super::graph::{Plot, hit_test};

#[derive(Clone, Copy)]
struct DragStart { band: usize, start: Band, offset: (f64, f64), fine: bool, q_mode: bool }

fn dragged_band(start: Band, dx: f64, dy: f64, plot: Plot, fine: bool, q_mode: bool) -> Band {
    let scale = if fine { 0.15 } else { 1.0 };
    let (dx, dy) = (dx * scale, dy * scale);
    let mut band = start;
    if q_mode {
        if dy != 0.0 { band.q = round_q(start.q * 2f64.powf(-dy / 60.0)); }
    } else {
        band.freq = plot.freq(plot.x(start.freq) + dx).round();
        if has_gain(start.kind) {
            let steps = if fine { 10.0 } else { 2.0 };
            let delta = ((plot.db(plot.y(start.gain_db) + dy) - start.gain_db) * steps).round() / steps;
            band.gain_db = (start.gain_db + delta).clamp(-GAIN_DB, GAIN_DB);
        }
    }
    band
}

impl Eq {
    pub(super) fn graph(self: &Rc<Self>, input: usize) -> gtk::DrawingArea {
        let area = gtk::DrawingArea::builder().content_height(72).hexpand(true).vexpand(true).focusable(true).build();
        area.set_tooltip_text(Some(&format!("Drag a node: frequency + gain · Shift: fine drag · Ctrl/{} + vertical drag: Q\nWheel over node: Q (follows knob wheel scope and hold-key settings)\nDouble-click node: reset · Double-click empty graph: enable a disabled bell\nRight-click node: band menu · Arrow keys: nudge selected band · Tab/Shift+Tab: cycle bands · Escape: leave graph", crate::widgets::OPTION_KEY)));
        let pointer = Rc::new(Cell::new(None::<(f64, f64)>));
        let (me, p) = (self.clone(), pointer.clone());
        area.set_draw_func(move |area, cr, w, h| {
            me.draw_graph(input, area, cr, f64::from(w), f64::from(h), p.get());
        });
        let motion = gtk::EventControllerMotion::new();
        let (p, a) = (pointer.clone(), area.clone());
        motion.connect_motion(move |_, x, y| { p.set(Some((x, y))); a.queue_draw(); });
        let (p, a) = (pointer.clone(), area.clone());
        motion.connect_leave(move |_| { p.set(None); a.queue_draw(); });
        area.add_controller(motion);

        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        click.connect_pressed(move |g, count, x, y| {
            let Some(widget) = g.widget() else { return };
            widget.grab_focus();
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            let hit = hit_test(&me.bands.borrow()[input], plot, x, y);
            if let Some(n) = hit {
                me.selected[input].set(n);
                if g.current_button() == 3 { me.band_menu(input, n, &widget, x, y); }
                else if count == 2 { me.reset(input, n); }
                me.refresh();
            } else if count == 2 && g.current_button() == 1 && plot.contains(x, y)
                && let Some(n) = me.enabled[input].iter().position(|v| !v.get())
            {
                me.bands.borrow_mut()[input][n] = Band { kind: FilterType::Parametric, freq: plot.freq(x).round(), gain_db: 0.0, q: 2.0 };
                me.enabled[input][n].set(true);
                me.selected[input].set(n);
                me.changed(input, n);
            }
        });
        area.add_controller(click.clone());
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let active = Rc::new(Cell::new(None::<DragStart>));
        let (me, state) = (self.clone(), active.clone());
        drag.connect_drag_begin(move |g, x, y| {
            let Some(widget) = g.widget() else { return };
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            state.set(None);
            let Some(n) = hit_test(&me.bands.borrow()[input], plot, x, y) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            widget.grab_focus();
            me.selected[input].set(n);
            let b = me.bands.borrow()[input][n];
            let modifiers = g.current_event_state();
            state.set(Some(DragStart { band: n, start: b, offset: (0.0, 0.0), fine: modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK), q_mode: modifiers.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) }));
            me.refresh();
        });
        let (me, state) = (self.clone(), active.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(mut st), Some(widget)) = (state.get(), g.widget()) else { return };
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            let modifiers = g.current_event_state();
            let fine = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let q_mode = modifiers.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK);
            if fine != st.fine || q_mode != st.q_mode {
                let start = me.bands.borrow()[input][st.band];
                st = DragStart { start, offset: (dx, dy), fine, q_mode, ..st };
                state.set(Some(st));
            }
            me.bands.borrow_mut()[input][st.band] = dragged_band(st.start, dx - st.offset.0, dy - st.offset.1, plot, fine, q_mode);
            me.changed(input, st.band);
        });
        drag.connect_drag_end(move |_, _, _| active.set(None));
        area.add_controller(drag.clone());
        click.group_with(&drag);
        use gtk::EventControllerScrollFlags as Flags;
        let flags = if cfg!(target_os = "macos") { Flags::BOTH_AXES } else { Flags::VERTICAL };
        let scroll = gtk::EventControllerScroll::new(flags);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        #[cfg(target_os = "macos")]
        let trackpad = crate::wheel::TrackpadSteps::new(&scroll);
        let (me, p) = (self.clone(), pointer);
        scroll.connect_scroll(move |c, _dx, dy| {
            let vertical = !cfg!(target_os = "macos") || dy.abs() > _dx.abs();
            if !vertical || dy == 0.0 || !crate::wheel::knob_allowed(c.current_event_state()) {
                #[cfg(target_os = "macos")]
                trackpad.reset();
                return gtk::glib::Propagation::Proceed;
            }
            let (Some(widget), Some((x, y))) = (c.widget(), p.get()) else { return gtk::glib::Propagation::Proceed };
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            let Some(n) = hit_test(&me.bands.borrow()[input], plot, x, y) else {
                #[cfg(target_os = "macos")]
                trackpad.reset();
                return gtk::glib::Propagation::Proceed;
            };
            #[cfg(target_os = "macos")]
            let dy = trackpad.take(dy, c.unit());
            if dy == 0.0 {
                return gtk::glib::Propagation::Stop;
            }
            me.selected[input].set(n);
            {
                let mut bands = me.bands.borrow_mut();
                bands[input][n].q = round_q(bands[input][n].q * 2f64.powf(-dy / 6.0));
            }
            me.changed(input, n);
            gtk::glib::Propagation::Stop
        });
        area.add_controller(scroll);
        let key = gtk::EventControllerKey::new();
        let me = self.clone();
        key.connect_key_pressed(move |c, key, _, modifiers| {
            let fine = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            match key {
                gtk::gdk::Key::Left => me.step_value(input, 0, -1.0, fine),
                gtk::gdk::Key::Right => me.step_value(input, 0, 1.0, fine),
                gtk::gdk::Key::Up => me.step_value(input, 1, 1.0, fine),
                gtk::gdk::Key::Down => me.step_value(input, 1, -1.0, fine),
                gtk::gdk::Key::Tab | gtk::gdk::Key::ISO_Left_Tab => {
                    me.selected[input].set((me.selected[input].get() + if fine { 3 } else { 1 }) % 4);
                    me.refresh();
                }
                gtk::gdk::Key::Escape => {
                    if let Some(root) = c.widget().and_then(|w| w.root()).and_downcast::<gtk::Window>() { gtk::prelude::GtkWindowExt::set_focus(&root, None::<&gtk::Widget>); }
                }
                _ => return gtk::glib::Propagation::Proceed,
            }
            gtk::glib::Propagation::Stop
        });
        area.add_controller(key);
        area
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fine_drag_and_mode_changes_keep_current_position() {
        let plot = Plot::new(1000.0, 400.0, 3.0);
        let start = Band { gain_db: 8.3, ..USER_BAND_DEFAULTS[1] };
        // Changing modifiers rebases the drag at its current band, even off the visible scale.
        for fine in [true, false] {
            for q_mode in [true, false] {
                assert_eq!(dragged_band(start, 0.0, 0.0, plot, fine, q_mode), start);
            }
        }
        let normal = dragged_band(start, 50.0, -50.0, plot, false, false);
        let fine = dragged_band(start, 50.0, -50.0, plot, true, false);
        assert!(normal.freq > fine.freq && fine.freq > start.freq);
        assert!(normal.gain_db > fine.gain_db && fine.gain_db > start.gain_db);
        let q = dragged_band(start, 50.0, -60.0, plot, false, true);
        assert_eq!(q.q, 4.0);
        assert_eq!(q.freq, start.freq);
        assert_eq!(q.gain_db, start.gain_db);
        let cut = Band { kind: FilterType::LowPass2, ..start };
        assert_eq!(dragged_band(cut, 0.0, -50.0, plot, false, false).gain_db, cut.gain_db);
    }
}

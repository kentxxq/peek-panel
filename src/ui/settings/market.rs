use super::*;
use crate::core::market::{self, Colors, MarketConfig, Source, Stock, INTERVALS};
use gpui::{EntityInputHandler, ElementInputHandler, FocusHandle, UTF16Selection, canvas};
use std::ops::Range;

pub(super) struct Search {
    focus: FocusHandle,
    text: String,
    marked: Option<Range<usize>>,
    results: Vec<Stock>,
    pending: Option<gpui::Task<()>>,
    empty: bool,
}

impl Search {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self { focus: cx.focus_handle(), text: String::new(), marked: None,
            results: vec![], pending: None, empty: false }
    }
}

struct DragStock(String);
impl Render for DragStock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().bg(rgb(BG_WINDOW)).p_2().child(self.0.clone())
    }
}

impl SettingsView {
    fn change_market(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut MarketConfig)) {
        let mut cfg = self.store.market.borrow().clone();
        change(&mut cfg);
        if !cfg.enabled { self.search = Search::new(cx); }
        self.ui_state.update_market(cfg.clone(), true);
        self.store.market.send_replace(cfg);
        cx.notify();
    }

    fn lookup(&mut self, cx: &mut Context<Self>) {
        self.search.pending = None;
        self.search.results.clear();
        self.search.empty = false;
        cx.notify();
        let query = self.search.text.trim().to_owned();
        if query.is_empty() || self.search.marked.is_some() { return }
        let Some(runtime) = self.store.runtime.get().cloned() else { return };
        let config = self.store.market.clone();
        self.search.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let mut changes = config.subscribe();
            let results = runtime.spawn(async move {
                let source = changes.borrow_and_update().source;
                if !changes.borrow().enabled { return vec![] }
                tokio::select! {
                    result = market::search(&query, source) => result,
                    _ = changes.changed() => vec![],
                }
            }).await.unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.search.empty = results.is_empty();
                view.search.results = results;
                cx.notify();
            });
        }));
    }

    pub(super) fn render_market(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.store.market.borrow().clone();
        let mut card = section_card().child(setting_row("股票行情", toggle_switch("market", cfg.enabled,
            cx.listener(|this, _, _, cx| this.change_market(cx, |c| c.enabled = !c.enabled)))));
        if !cfg.enabled { return section_page("股票行情", vec![card.into_any_element()]) }
        macro_rules! options {
            ($field:ident, $items:expr) => {{
                let mut group = div().flex().gap_1();
                for (i, (value, label)) in $items.into_iter().enumerate() {
                    group = group.child(segment_button(ElementId::named_usize(stringify!($field), i),
                        label.to_string(), cfg.$field == value, cx.listener(move |this, _, _, cx| {
                            this.change_market(cx, |c| c.$field = value);
                        })));
                }
                group.into_any_element()
            }}
        }
        card = card.child(row_divider()).child(setting_row("报价源", options!(source,
            [(Source::Auto,"自动"), (Source::Tencent,"腾讯"), (Source::Sina,"新浪")])))
            .child(row_divider()).child(setting_row("刷新间隔", options!(refresh_secs,
                INTERVALS.map(|v| (v, format!("{v} 秒"))))))
            .child(row_divider()).child(setting_row("涨跌颜色", options!(color_scheme,
                [(Colors::RedUp,"红涨绿跌"), (Colors::GreenUp,"绿涨红跌")])))
            .child(row_divider()).child(setting_row("分时图", toggle_switch("market-chart", cfg.show_chart,
                cx.listener(|this, _, _, cx| this.change_market(cx, |c| c.show_chart = !c.show_chart)))))
            .child(row_divider()).child(setting_row("行情数据", action_button("market-refresh","立即刷新",false,
                cx.listener(|this, _, _, _| this.store.market_refresh.notify_one()))));
        let entity = cx.entity();
        let focus = self.search.focus.clone();
        let field = div().id("search-stock").track_focus(&focus).relative().w(px(220.)).p_2()
            .bg(rgba(BG_CONTROL)).rounded_md().cursor_text()
            .focus(|s| s.border_1().border_color(rgb(theme::COLOR_INFO)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| w.focus(&this.search.focus, cx)))
            .on_key_down(cx.listener(|this, key: &gpui::KeyDownEvent, w, cx| {
                if key.keystroke.key == "backspace" {
                    this.search.text.pop();
                    this.search.marked = None;
                    this.lookup(cx);
                } else if key.keystroke.key == "v" && (key.keystroke.modifiers.control || key.keystroke.modifiers.platform)
                    && let Some(item) = cx.read_from_clipboard() {
                    this.paste(item, w, cx);
                }
            }))
            .child(self.search.text.clone())
            .child(canvas(|_,_,_| (), move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
            }).absolute().size_full().left_0().top_0());
        let mut list = section_card().child(setting_row("搜索股票", div().flex().items_center().gap_1()
            .child(field).child(action_button("clear-stock","清空",false,cx.listener(|this, _, _, cx| {
                this.search.text.clear();
                this.search.marked = None;
                this.lookup(cx);
            }))).into_any_element()));
        if self.search.empty { list = list.child("未找到匹配股票"); }
        for (i, item) in self.search.results.iter().filter(|s| !cfg.watchlist.iter().any(|v| v.symbol == s.symbol)).enumerate() {
            let stock = item.clone();
            list = list.child(div().flex().justify_between().items_center().p_2()
                .child(format!("{}  {}", item.name, item.symbol))
                .child(action_button(ElementId::named_usize("add-stock", i), "添加", true,
                    cx.listener(move |this, _, _, cx| this.change_market(cx, |c| {
                        if !c.watchlist.iter().any(|s| s.symbol == stock.symbol) { c.watchlist.push(stock.clone()); }
                    })))));
        }
        for (i, stock) in cfg.watchlist.iter().enumerate() {
            let label = format!("{}  {}", stock.name, stock.symbol);
            let row = div().id(ElementId::named_usize("stock", i)).flex().items_center().gap_2().p_2()
                .on_drop(cx.listener(move |this, from: &usize, _, cx| this.change_market(cx, |c| {
                    if *from < c.watchlist.len() && i < c.watchlist.len() {
                        let item = c.watchlist.remove(*from);
                        c.watchlist.insert(i, item);
                    }
                })))
                .child(div().id(ElementId::named_usize("drag-stock", i)).flex_1().cursor_move()
                    .child(label.clone()).on_drag(i, move |_, _, _, cx| cx.new(|_| DragStock(label.clone()))))
                .when(cfg!(target_os="windows"), |row| row.child("任务栏置顶")
                    .child(toggle_switch(ElementId::named_usize("pin-stock", i), stock.taskbar,
                        cx.listener(move |this, _, _, cx| this.change_market(cx, |c| {
                            if let Some(s) = c.watchlist.get_mut(i) { s.taskbar = !s.taskbar; }
                        })))))
                .child(action_button(ElementId::named_usize("delete-stock", i), "删除", false,
                    cx.listener(move |this, _, _, cx| this.change_market(cx, |c| {
                        if i < c.watchlist.len() { c.watchlist.remove(i); }
                    }))));
            list = list.child(row_divider()).child(row);
        }
        section_page("股票行情", vec![card.into_any_element(), list.into_any_element()])
    }
}

// 单行搜索框只在末尾输入，系统输入法的范围按 UTF-16 计数。
impl EntityInputHandler for SettingsView {
    fn text_for_range(&mut self, r: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        String::from_utf16(self.search.text.encode_utf16().collect::<Vec<_>>().get(r)?).ok()
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.search.text.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.search.marked.clone()
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.search.marked = None;
        self.lookup(cx);
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let mut value: Vec<_> = self.search.text.encode_utf16().collect();
        let range = r.or(self.search.marked.take()).unwrap_or(value.len()..value.len());
        if range.end > value.len() || range.start > range.end { return }
        value.splice(range, text.trim_matches(['\r','\n']).encode_utf16());
        self.search.text = String::from_utf16_lossy(&value).chars().take(40).collect();
        self.lookup(cx);
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, w: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(r, text, w, cx);
        self.search.pending = None;
        let end = self.search.text.encode_utf16().count();
        self.search.marked = Some(end.saturating_sub(text.encode_utf16().count())..end);
    }
    fn bounds_for_range(&mut self, _: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> { Some(b) }
    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { None }
}

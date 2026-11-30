use super::*;
use crate::metrics::{ApplicationGroup, Process};
use gtk::{gio, pango};
use std::{cmp::Ordering, collections::BTreeMap, marker::PhantomData};

pub struct Processes {
    pub root: gtk::Box,
    views: gtk::Stack,
    latest: Rc<RefCell<Vec<Process>>>,
    processes: Table<Process>,
    applications: Table<ApplicationGroup>,
}

impl Processes {
    pub fn new(window: &gtk::ApplicationWindow) -> Self {
        let root = page("Procesos");
        let switcher = gtk::StackSwitcher::new();
        let views = gtk::Stack::new();
        views.set_vexpand(true);
        switcher.set_stack(Some(&views));
        switcher.set_halign(gtk::Align::Start);
        root.append(&switcher);

        let processes = Table::new(
            "Buscar por nombre, PID o usuario",
            [
                Column::text(
                    "Proceso",
                    0,
                    |p: &Process| p.name.clone(),
                    |a, b| a.name.cmp(&b.name),
                ),
                Column::number(
                    "PID",
                    75,
                    |p: &Process| p.id.pid.to_string(),
                    |a, b| a.id.pid.cmp(&b.id.pid),
                ),
                Column::text(
                    "Usuario",
                    111,
                    |p: &Process| p.user.clone(),
                    |a, b| a.user.cmp(&b.user),
                ),
                Column::text(
                    "Estado",
                    121,
                    |p: &Process| p.state.clone(),
                    |a, b| a.state.cmp(&b.state),
                ),
                Column::number(
                    "CPU",
                    90,
                    |p: &Process| percent(p.cpu),
                    |a, b| a.cpu.total_cmp(&b.cpu),
                ),
                Column::number(
                    "RAM (RSS)",
                    127,
                    |p: &Process| bytes(p.rss),
                    |a, b| a.rss.cmp(&b.rss),
                ),
            ],
            5,
        );
        processes
            .footer
            .set_text("CPU como porcentaje del equipo · RSS = memoria residente");
        processes.connect_details("Detalles", window, process_detail);
        views.add_titled(&processes.root, Some("process-list"), "Todos los procesos");

        let applications = Table::new(
            "Buscar por aplicación o usuario",
            [
                Column::text(
                    "Aplicación",
                    0,
                    |a: &ApplicationGroup| a.name.clone(),
                    |a, b| a.name.cmp(&b.name),
                ),
                Column::text(
                    "Usuario",
                    130,
                    |a: &ApplicationGroup| a.user.clone(),
                    |a, b| a.user.cmp(&b.user),
                ),
                Column::number(
                    "Procesos",
                    105,
                    |a: &ApplicationGroup| a.processes.len().to_string(),
                    |a, b| a.processes.len().cmp(&b.processes.len()),
                ),
                Column::number(
                    "CPU",
                    100,
                    |a: &ApplicationGroup| percent(a.cpu),
                    |a, b| a.cpu.total_cmp(&b.cpu),
                ),
            ],
            3,
        );
        applications
            .footer
            .set_text("Agrupación por aplicación de escritorio o ejecutable del mismo usuario");
        applications.connect_details("Medir RAM del grupo", window, application_detail);
        views.add_titled(&applications.root, Some("app-list"), "Por aplicación");
        root.append(&views);

        let latest = Rc::new(RefCell::new(Vec::new()));
        views.connect_visible_child_name_notify({
            let latest = latest.clone();
            let processes = processes.clone();
            let applications = applications.clone();
            move |views| update_visible(views, &latest.borrow(), &processes, &applications)
        });
        Self {
            root,
            views,
            latest,
            processes,
            applications,
        }
    }

    pub fn update(&self, snapshot: Vec<Process>) {
        *self.latest.borrow_mut() = snapshot;
        update_visible(
            &self.views,
            &self.latest.borrow(),
            &self.processes,
            &self.applications,
        );
    }
}

fn update_visible(
    views: &gtk::Stack,
    snapshot: &[Process],
    processes: &Table<Process>,
    applications: &Table<ApplicationGroup>,
) {
    if views.visible_child_name().as_deref() == Some("app-list") {
        applications.update(metrics::applications(snapshot));
    } else {
        processes.update(snapshot.to_vec());
    }
}

trait Row: Clone + 'static {
    type Key: Ord;
    fn key(&self) -> Self::Key;
    fn matches(&self, term: &str) -> bool;
    fn same_columns(&self, other: &Self) -> bool;
}

impl Row for Process {
    type Key = metrics::Identity;

    fn key(&self) -> Self::Key {
        self.id
    }

    fn matches(&self, term: &str) -> bool {
        self.name.to_lowercase().contains(term)
            || self.user.to_lowercase().contains(term)
            || self.id.pid.to_string().contains(term)
    }

    fn same_columns(&self, other: &Self) -> bool {
        self.name == other.name
            && self.user == other.user
            && self.state == other.state
            && self.cpu == other.cpu
            && self.rss == other.rss
    }
}

impl Row for ApplicationGroup {
    type Key = String;

    fn key(&self) -> Self::Key {
        self.key.clone()
    }

    fn matches(&self, term: &str) -> bool {
        self.name.to_lowercase().contains(term) || self.user.to_lowercase().contains(term)
    }

    fn same_columns(&self, other: &Self) -> bool {
        self.name == other.name
            && self.user == other.user
            && self.cpu == other.cpu
            && self.processes.len() == other.processes.len()
    }
}

struct Column<T> {
    title: &'static str,
    width: i32,
    numeric: bool,
    text: fn(&T) -> String,
    compare: fn(&T, &T) -> Ordering,
}

impl<T> Column<T> {
    fn text(
        title: &'static str,
        width: i32,
        text: fn(&T) -> String,
        compare: fn(&T, &T) -> Ordering,
    ) -> Self {
        Self {
            title,
            width,
            text,
            compare,
            numeric: false,
        }
    }

    fn number(
        title: &'static str,
        width: i32,
        text: fn(&T) -> String,
        compare: fn(&T, &T) -> Ordering,
    ) -> Self {
        Self {
            title,
            width,
            text,
            compare,
            numeric: true,
        }
    }
}

#[derive(Clone)]
struct Table<T> {
    root: gtk::Box,
    footer: gtk::Label,
    store: gio::ListStore,
    sorted: gtk::SortListModel,
    selection: gtk::SingleSelection,
    view: gtk::ColumnView,
    toolbar: gtk::Box,
    _row: PhantomData<T>,
}

impl<T: Row> Table<T> {
    fn new(
        placeholder: &str,
        columns: impl IntoIterator<Item = Column<T>>,
        initial_sort: usize,
    ) -> Self {
        let root = vbox(10);
        let toolbar = hbox(10);
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some(placeholder));
        entry.set_hexpand(true);
        toolbar.append(&entry);
        root.append(&toolbar);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let phrase = Rc::new(RefCell::new(String::new()));
        let filter = gtk::CustomFilter::new({
            let phrase = phrase.clone();
            move |object| {
                let phrase = phrase.borrow();
                phrase.is_empty()
                    || object
                        .downcast_ref::<glib::BoxedAnyObject>()
                        .is_some_and(|row| row.borrow::<T>().matches(&phrase))
            }
        });
        entry.connect_search_changed({
            let filter = filter.clone();
            move |entry| {
                let query = entry.text().trim().to_lowercase();
                if *phrase.borrow() != query {
                    *phrase.borrow_mut() = query;
                    filter.changed(gtk::FilterChange::Different);
                }
            }
        });
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter));
        let sorted = gtk::SortListModel::new(Some(filtered), None::<gtk::Sorter>);
        let selection = gtk::SingleSelection::new(Some(sorted.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.set_vexpand(true);
        view.set_show_row_separators(true);
        let mut default = None;
        for (index, column) in columns.into_iter().enumerate() {
            let widget = Self::column(column);
            view.append_column(&widget);
            if index == initial_sort {
                default = Some(widget);
            }
        }
        sorted.set_sorter(view.sorter().as_ref());
        view.sort_by_column(default.as_ref(), gtk::SortType::Descending);
        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.add_named(&scroll(&view), Some("rows"));
        stack.add_named(&empty("No hay resultados"), Some("empty"));
        let choose = |sorted: &gtk::SortListModel, stack: &gtk::Stack| {
            stack.set_visible_child_name(if sorted.n_items() == 0 {
                "empty"
            } else {
                "rows"
            });
        };
        choose(&sorted, &stack);
        sorted.connect_items_changed({
            let stack = stack.downgrade();
            move |sorted, _, _, _| {
                if let Some(stack) = stack.upgrade() {
                    choose(sorted, &stack);
                }
            }
        });
        root.append(&frame(&stack));

        let footer = label("", "muted");
        root.append(&footer);
        Self {
            root,
            footer,
            store,
            sorted,
            selection,
            view,
            toolbar,
            _row: PhantomData,
        }
    }

    fn column(data: Column<T>) -> gtk::ColumnViewColumn {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let label = label("", if data.numeric { "mono" } else { "" });
            label.set_xalign(if data.numeric { 1. } else { 0. });
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_margin_start(7);
            label.set_margin_end(7);
            label.set_margin_top(2);
            label.set_margin_bottom(2);
            item.set_child(Some(&label));
        });
        factory.connect_bind(move |_, item| {
            let row = item.item().and_downcast::<glib::BoxedAnyObject>();
            let child = item.child().and_downcast::<gtk::Label>();
            if let (Some(row), Some(child)) = (row, child) {
                let value = (data.text)(&row.borrow::<T>());
                child.set_text(&value);
                child.set_tooltip_text((!data.numeric).then_some(&value));
            }
        });

        let widget = gtk::ColumnViewColumn::new(Some(data.title), Some(factory));
        widget.set_resizable(true);
        if data.width == 0 {
            widget.set_expand(true);
        } else {
            widget.set_fixed_width(data.width);
        }
        let sorter = gtk::CustomSorter::new(move |a, b| {
            match (
                a.downcast_ref::<glib::BoxedAnyObject>(),
                b.downcast_ref::<glib::BoxedAnyObject>(),
            ) {
                (Some(a), Some(b)) => match (data.compare)(&a.borrow::<T>(), &b.borrow::<T>()) {
                    Ordering::Less => gtk::Ordering::Smaller,
                    Ordering::Equal => gtk::Ordering::Equal,
                    Ordering::Greater => gtk::Ordering::Larger,
                },
                _ => gtk::Ordering::Equal,
            }
        });
        widget.set_sorter(Some(&sorter));
        widget
    }

    fn update(&self, rows: Vec<T>) {
        let selected_key = || {
            self.selection
                .selected_item()
                .and_downcast::<glib::BoxedAnyObject>()
                .map(|row| row.borrow::<T>().key())
        };
        let selected = selected_key();
        update_store(&self.store, rows);
        if let Some(selected) = selected
            && selected_key().as_ref() != Some(&selected)
        {
            let position = (0..self.sorted.n_items()).find(|&position| {
                self.sorted
                    .item(position)
                    .and_downcast::<glib::BoxedAnyObject>()
                    .is_some_and(|row| row.borrow::<T>().key() == selected)
            });
            self.selection
                .set_selected(position.unwrap_or(gtk::INVALID_LIST_POSITION));
        }
    }

    fn connect_details(
        &self,
        text: &str,
        window: &gtk::ApplicationWindow,
        show: fn(&gtk::Window, T),
    ) {
        let details = button(text);
        details.set_sensitive(false);
        self.toolbar.append(&details);
        self.selection.connect_selected_item_notify({
            let details = details.downgrade();
            move |selection| {
                if let Some(details) = details.upgrade() {
                    details.set_sensitive(selection.selected_item().is_some());
                }
            }
        });
        let parent = window.downgrade();
        details.connect_clicked({
            let selection = self.selection.clone();
            let parent = parent.clone();
            move |_| {
                if let (Some(window), Some(row)) = (
                    parent.upgrade(),
                    selection
                        .selected_item()
                        .and_downcast::<glib::BoxedAnyObject>(),
                ) {
                    let data = row.borrow::<T>().clone();
                    show(window.upcast_ref(), data);
                }
            }
        });
        self.view.connect_activate({
            let sorted = self.sorted.clone();
            move |_, index| {
                if let (Some(window), Some(row)) = (
                    parent.upgrade(),
                    sorted.item(index).and_downcast::<glib::BoxedAnyObject>(),
                ) {
                    let data = row.borrow::<T>().clone();
                    show(window.upcast_ref(), data);
                }
            }
        });
    }
}

fn update_store<T: Row>(store: &gio::ListStore, rows: Vec<T>) {
    let mut upcoming: BTreeMap<_, _> = rows.into_iter().map(|row| (row.key(), row)).collect();
    let existing: Vec<_> = store
        .iter::<glib::BoxedAnyObject>()
        .filter_map(Result::ok)
        .collect();
    let mut position = 0;
    let mut removed = 0;
    let mut additions = Vec::new();

    for item in existing {
        let Some(updated) = upcoming.remove(&item.borrow::<T>().key()) else {
            removed += 1;
            continue;
        };
        if !item.borrow::<T>().same_columns(&updated) {
            removed += 1;
            additions.push(glib::BoxedAnyObject::new(updated));
            continue;
        }
        if removed > 0 || !additions.is_empty() {
            store.splice(position, removed, &additions);
            position += additions.len() as u32;
            removed = 0;
            additions.clear();
        }
        // Unchanged columns can keep the row and still expose current detail data.
        *item.borrow_mut::<T>() = updated;
        position += 1;
    }
    additions.extend(upcoming.into_values().map(glib::BoxedAnyObject::new));
    if removed > 0 || !additions.is_empty() {
        store.splice(position, removed, &additions);
    }
}

fn process_detail(parent: &gtk::Window, process: Process) {
    let detail = dialog(parent, "Detalles del proceso");
    let content = detail.content_area();
    content.append(&wrapped(&process.name, "section-title"));
    let grid = gtk::Grid::builder()
        .column_spacing(20)
        .row_spacing(7)
        .build();
    let fields = [
        ("PID", process.id.pid.to_string()),
        (
            "Proceso padre",
            process
                .parent
                .map_or_else(|| "—".into(), |pid| pid.to_string()),
        ),
        ("Usuario", process.user),
        ("Estado", process.state),
        ("CPU", percent(process.cpu)),
        ("RAM residente", bytes(process.rss)),
        ("Tiempo activo", elapsed(process.runtime)),
    ];
    for (index, (field, value)) in fields.iter().enumerate() {
        grid.attach(&label(field, "muted"), 0, index as i32, 1, 1);
        grid.attach(&label(value, "mono"), 1, index as i32, 1, 1);
    }
    let disk_io = label("Leyendo…", "mono");
    grid.attach(
        &label("E/S acumulada", "muted"),
        0,
        fields.len() as i32,
        1,
        1,
    );
    grid.attach(&disk_io, 1, fields.len() as i32, 1, 1);
    content.append(&grid);
    content.append(&label("Comando", "muted"));
    let command = wrapped("Leyendo…", "mono");
    command.set_selectable(true);
    command.set_max_width_chars(56);
    let command_scroll = scroll(&command);
    command_scroll.set_max_content_height(125);
    command_scroll.set_propagate_natural_height(true);
    content.append(&command_scroll);
    let status = wrapped("", "muted");
    content.append(&status);

    let id = process.id;
    let executable = process.executable;
    background::<Option<metrics::Details>>(
        move || Ok(metrics::details(id)),
        move |result| {
            let Some(details) = result.ok().flatten() else {
                command.set_text("No disponible");
                disk_io.set_text("No disponible");
                return;
            };
            let command_text = details
                .command
                .or_else(|| executable.map(|p| p.display().to_string()))
                .unwrap_or_else(|| "No disponible".into());
            command.set_text(&command_text);
            disk_io.set_text(&details.disk_io.map_or_else(
                || "No disponible".into(),
                |(read, written)| format!("{} leídos · {} escritos", bytes(read), bytes(written)),
            ));
        },
    );

    detail.add_button("Cerrar", gtk::ResponseType::Close);
    if metrics::can_terminate(id) {
        detail.add_button("Finalizar…", gtk::ResponseType::Other(1));
    }
    detail.set_default_response(gtk::ResponseType::Close);
    detail.connect_response(move |detail, response| {
        if response != gtk::ResponseType::Other(1) {
            detail.close();
            return;
        }
        let message = wrapped(
            &format!(
                "Se solicitará el cierre del proceso {} (PID {}).",
                process.name, id.pid
            ),
            "",
        );
        confirmation(
            detail.upcast_ref(),
            "Finalizar proceso",
            &message,
            "Finalizar",
            {
                let status = status.clone();
                let detail = detail.downgrade();
                move |accepted| {
                    if !accepted {
                        return;
                    }
                    if let Some(detail) = detail.upgrade() {
                        detail.set_response_sensitive(gtk::ResponseType::Other(1), false);
                    }
                    background(
                        move || metrics::terminate(id),
                        move |result| match result {
                            Ok(()) => status.set_text("Solicitud de cierre enviada."),
                            Err(error) => {
                                status.set_text(&error);
                                if let Some(detail) = detail.upgrade() {
                                    detail
                                        .set_response_sensitive(gtk::ResponseType::Other(1), true);
                                }
                            }
                        },
                    );
                }
            },
        );
    });
    detail.present();
}

fn elapsed(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = seconds / 3600 % 24;
    let minutes = seconds / 60 % 60;
    if days > 0 {
        format!("{days} d {hours} h {minutes} min")
    } else if hours > 0 {
        format!("{hours} h {minutes} min")
    } else if minutes > 0 {
        format!("{minutes} min {} s", seconds % 60)
    } else {
        format!("{seconds} s")
    }
}

fn application_detail(parent: &gtk::Window, group: ApplicationGroup) {
    let detail = dialog(parent, "Memoria por aplicación");
    let content = detail.content_area();
    content.append(&wrapped(&group.name, "section-title"));
    content.append(&label(
        &format!("{} procesos · {}", group.processes.len(), group.user),
        "muted",
    ));
    let ram = label("Calculando PSS…", "metric-value");
    content.append(&ram);
    let coverage = wrapped(
        "PSS distribuye la memoria compartida entre los procesos.",
        "muted",
    );
    content.append(&coverage);
    let count = group.processes.len();
    background(
        move || Ok(metrics::proportional_memory(&group.processes)),
        move |result| match result {
            Ok((value, measured)) if measured > 0 => {
                ram.set_text(&bytes(value));
                coverage.set_text(&format!(
                    "Memoria proporcional (PSS) de {measured} de {count} procesos."
                ));
            }
            Ok(_) => {
                ram.set_text("No disponible");
                coverage
                    .set_text("Linux no permite leer la memoria proporcional de estos procesos.");
            }
            Err(err) => ram.set_text(&err),
        },
    );
    detail.add_button("Cerrar", gtk::ResponseType::Close);
    detail.connect_response(|dialog, _| dialog.close());
    detail.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct TestRow(u32, &'static str, u32);

    impl Row for TestRow {
        type Key = u32;

        fn key(&self) -> Self::Key {
            self.0
        }

        fn matches(&self, term: &str) -> bool {
            self.1.contains(term)
        }

        fn same_columns(&self, other: &Self) -> bool {
            self.1 == other.1
        }
    }

    #[test]
    fn reuses_unchanged_rows_and_keeps_their_details_current() {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let row_at = |index| {
            store
                .item(index)
                .and_downcast::<glib::BoxedAnyObject>()
                .unwrap()
        };
        update_store(
            &store,
            vec![
                TestRow(1, "a", 1),
                TestRow(2, "b", 1),
                TestRow(3, "c", 1),
                TestRow(4, "d", 1),
            ],
        );
        let first = row_at(0);
        let changed = row_at(1);
        let last = row_at(3);

        update_store(
            &store,
            vec![
                TestRow(1, "a", 2),
                TestRow(2, "B", 2),
                TestRow(4, "d", 2),
                TestRow(5, "e", 1),
            ],
        );
        assert_eq!(row_at(0), first);
        assert_eq!(first.borrow::<TestRow>().2, 2);
        assert_ne!(row_at(1), changed);
        assert_eq!(row_at(1).borrow::<TestRow>().1, "B");
        assert_eq!(row_at(2), last);
        assert_eq!(store.n_items(), 4);
        assert_eq!(row_at(3).borrow::<TestRow>().0, 5);
    }
}

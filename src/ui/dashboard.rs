use super::*;
use crate::storage::Volume;
use gtk::cairo;
use std::collections::VecDeque;

const HISTORY: Duration = Duration::from_secs(180);

pub struct Dashboard {
    pub root: gtk::Box,
    pub more: gtk::Button,
    cpu: gtk::Label,
    ram: gtk::Label,
    swap: gtk::Label,
    ram_note: gtk::Label,
    disk: gtk::Label,
    disk_note: gtk::Label,
    disk_bar: gtk::ProgressBar,
    cores: gtk::Box,
    core_charts: RefCell<Vec<(gtk::Label, Chart)>>,
    cpu_chart: Chart,
    ram_chart: Chart,
    top_rows: gtk::Box,
    top_labels: RefCell<Vec<[gtk::Label; 4]>>,
}

impl Dashboard {
    pub fn new() -> Self {
        let root = page("Panel");
        let cards = hbox(14);
        cards.set_homogeneous(true);

        let cpu_chart = Chart::new();
        let cpu = label("—", "metric-value");
        let cpu_card = metric("CPU", &cpu);
        cpu_card.append(&cpu_chart.area);
        cpu_card.append(&label("Últimos 3 minutos", "muted"));
        cards.append(&cpu_card);

        let ram_chart = Chart::new();
        let ram = label("—", "metric-value");
        let ram_card = metric("Memoria RAM", &ram);
        ram_card.append(&ram_chart.area);
        let ram_note = label("— disponible", "muted");
        ram_card.append(&ram_note);
        cards.append(&ram_card);

        let disk = label("—", "metric-value");
        let disk_card = metric("Partición /", &disk);
        let disk_bar = gtk::ProgressBar::new();
        disk_bar.set_valign(gtk::Align::Center);
        disk_bar.set_height_request(44);
        disk_card.append(&disk_bar);
        let disk_note = label("— disponible", "muted");
        disk_card.append(&disk_note);
        cards.append(&disk_card);
        root.append(&cards);

        let system = hbox(16);
        system.add_css_class("section-content");
        let cores = hbox(10);
        cores.set_hexpand(true);
        let core_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .hexpand(true)
            .child(&cores)
            .build();
        system.append(&label("CPU por núcleo", "metric-title"));
        system.append(&core_scroll);
        let swap = label("Swap  —", "mono");
        system.append(&swap);
        root.append(&frame(&system));

        let heading = hbox(12);
        let heading_title = label("Procesos con más RAM", "section-title");
        heading_title.set_hexpand(true);
        let more = button("Ver procesos →");
        heading.append(&heading_title);
        heading.append(&more);
        root.append(&heading);

        let list = vbox(0);
        let (header, _) = table_row(["Proceso", "PID", "CPU", "RAM residente"], true);
        list.append(&header);
        let top_rows = vbox(0);
        top_rows.append(&empty("Leyendo procesos…"));
        list.append(&top_rows);
        root.append(&frame(&list));

        Self {
            root,
            more,
            cpu,
            ram,
            swap,
            disk,
            ram_note,
            disk_note,
            disk_bar,
            cores,
            core_charts: RefCell::new(Vec::new()),
            cpu_chart,
            ram_chart,
            top_rows,
            top_labels: RefCell::new(Vec::new()),
        }
    }

    pub fn update(&self, snapshot: &metrics::Snapshot) {
        if let Some(panel) = &snapshot.panel {
            self.update_resources(panel);
        }
        if let Some((volumes, _)) = &snapshot.storage {
            self.update_disk(
                volumes
                    .iter()
                    .find(|item| item.mount == std::path::Path::new("/")),
            );
        }
        if let Some(processes) = &snapshot.processes {
            self.update_top(processes);
        }
    }

    fn update_resources(&self, snapshot: &metrics::PanelMetrics) {
        let used = snapshot.ram_total.saturating_sub(snapshot.ram_available);
        self.cpu.set_text(&percent(snapshot.cpu));
        self.cpu_chart
            .push(snapshot.sampled_at, f64::from(snapshot.cpu) / 100.);
        self.ram.set_text(&bytes(used));
        self.ram_note.set_text(&format!(
            "{} disponibles de {}",
            bytes(snapshot.ram_available),
            bytes(snapshot.ram_total)
        ));
        self.ram_chart
            .push(snapshot.sampled_at, fraction(used, snapshot.ram_total));
        self.swap.set_text(&if snapshot.swap_total == 0 {
            "Swap  Desactivada".into()
        } else {
            format!(
                "Swap  {} / {}",
                bytes(snapshot.swap_used),
                bytes(snapshot.swap_total)
            )
        });

        let mut cores = self.core_charts.borrow_mut();
        if cores.len() != snapshot.cores.len() {
            clear(&self.cores);
            *cores = snapshot
                .cores
                .iter()
                .map(|_| {
                    let value = label("", "mono");
                    let chart = Chart::with_size(68, 18);
                    let panel = hbox(7);
                    panel.append(&value);
                    panel.append(&chart.area);
                    self.cores.append(&panel);
                    (value, chart)
                })
                .collect();
        }
        for (index, (&core, (label, chart))) in snapshot.cores.iter().zip(cores.iter()).enumerate()
        {
            label.set_text(&format!("{index} · {}", percent(core)));
            chart.push(snapshot.sampled_at, f64::from(core) / 100.);
        }
    }

    fn update_top(&self, processes: &[metrics::Process]) {
        let mut sorted: Vec<_> = processes.iter().collect();
        sorted.sort_unstable_by_key(|process| (std::cmp::Reverse(process.rss), process.id.pid));
        let count = sorted.len().min(5);
        let mut labels = self.top_labels.borrow_mut();
        if labels.len() != count {
            clear(&self.top_rows);
            *labels = (0..count)
                .map(|_| {
                    let (row, labels) = table_row(["", "", "", ""], false);
                    self.top_rows.append(&row);
                    labels
                })
                .collect();
        }
        for (process, labels) in sorted.iter().zip(labels.iter()) {
            for (value, label) in [
                process.name.clone(),
                process.id.pid.to_string(),
                percent(process.cpu),
                bytes(process.rss),
            ]
            .iter()
            .zip(labels)
            {
                label.set_text(value);
            }
        }
    }

    fn update_disk(&self, volume: Option<&Volume>) {
        if let Some(volume) = volume {
            let used = fraction(volume.used, volume.total);
            self.disk.set_text(&percent((used * 100.) as f32));
            self.disk_bar.set_fraction(used);
            self.disk_note.set_text(&format!(
                "{} disponibles de {}",
                bytes(volume.available),
                bytes(volume.total)
            ));
        } else {
            self.disk.set_text("—");
            self.disk_note.set_text("Capacidad no disponible");
            self.disk_bar.set_fraction(0.);
        }
    }
}

fn metric(text: &str, value: &gtk::Label) -> gtk::Box {
    let card = vbox(8);
    card.add_css_class("metric-card");
    card.append(&label(text, "metric-title"));
    card.append(value);
    card
}

fn table_row(values: [&str; 4], header: bool) -> (gtk::Box, [gtk::Label; 4]) {
    let row = hbox(16);
    row.add_css_class(if header { "table-header" } else { "table-row" });
    let labels = std::array::from_fn(|index| {
        let label = label(
            values[index],
            if index > 0 && !header { "mono" } else { "" },
        );
        if index == 0 {
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        } else {
            label.set_width_chars(if index == 3 { 14 } else { 8 });
            label.set_xalign(1.);
        }
        row.append(&label);
        label
    });
    (row, labels)
}

struct Chart {
    area: gtk::DrawingArea,
    values: Rc<RefCell<VecDeque<(Instant, f64)>>>,
}

impl Chart {
    fn new() -> Self {
        Self::with_size(0, 44)
    }

    fn with_size(width: i32, height: i32) -> Self {
        let area = gtk::DrawingArea::builder()
            .content_width(width)
            .content_height(height)
            .hexpand(width == 0)
            .build();
        let values = Rc::new(RefCell::new(VecDeque::new()));
        area.set_draw_func({
            let values = values.clone();
            move |_, cr, width, height| {
                draw(cr, f64::from(width), f64::from(height), &values.borrow())
            }
        });
        Self { area, values }
    }

    fn push(&self, now: Instant, value: f64) {
        let mut values = self.values.borrow_mut();
        while values
            .front()
            .is_some_and(|(sampled, _)| now - *sampled > HISTORY)
        {
            values.pop_front();
        }
        values.push_back((now, value.clamp(0., 1.)));
        self.area.queue_draw();
    }
}

fn draw(cr: &cairo::Context, width: f64, height: f64, values: &VecDeque<(Instant, f64)>) {
    let width = (width - 2.).max(1.);
    let height = (height - 4.).max(1.);
    cr.set_line_width(1.);
    cr.set_source_rgb(0.23, 0.23, 0.23);
    for row in [0., 0.5, 1.] {
        let y = 2. + row * height;
        cr.move_to(1., y);
        cr.line_to(width + 1., y);
    }
    let _ = cr.stroke();

    let Some(&(now, _)) = values.back() else {
        return;
    };
    cr.set_source_rgb(0.95, 0.95, 0.95);
    cr.set_line_width(1.6);
    let mut previous = None;
    for &(sampled, value) in values {
        let x = 1. + width * (1. - (now - sampled).as_secs_f64() / HISTORY.as_secs_f64());
        let y = 2. + height * (1. - value);
        if previous.is_none_or(|previous| sampled - previous > Sample::Panel.interval() * 2) {
            cr.move_to((x - 1.).max(1.), y);
        }
        cr.line_to(x, y);
        previous = Some(sampled);
    }
    let _ = cr.stroke();
}

use super::*;
use crate::{cleanup as cleaner, packages, storage};
use gtk::{gio, pango};
use std::path::PathBuf;

pub struct Storage {
    pub root: gtk::Box,
    volumes: gtk::Box,
    drives: gtk::Box,
}

impl Storage {
    pub fn new(window: &gtk::ApplicationWindow) -> Self {
        let root = page("Almacenamiento");
        let tools = hbox(14);
        let scan = button("Analizar carpeta…");
        tools.append(&scan);
        let status = wrapped("", "muted");
        status.set_hexpand(true);
        tools.append(&status);
        root.append(&tools);

        let content = vbox(12);
        content.append(&label("Particiones", "section-title"));
        let volumes = vbox(10);
        volumes.append(&frame(&empty("Leyendo particiones…")));
        content.append(&volumes);
        content.append(&label("Discos físicos", "section-title"));
        let drives = vbox(10);
        drives.append(&frame(&empty("Leyendo discos…")));
        content.append(&drives);
        root.append(&scroll(&content));

        let parent = window.downgrade();
        scan.connect_clicked(move |scan| {
            let Some(window) = parent.upgrade() else {
                return;
            };
            let chooser = gtk::FileChooserDialog::builder()
                .title("Elegir carpeta para analizar")
                .action(gtk::FileChooserAction::SelectFolder)
                .create_folders(false)
                .transient_for(&window)
                .modal(true)
                .destroy_with_parent(true)
                .build();
            chooser.add_css_class("monitor-dialog");
            chooser.add_button("Cancelar", gtk::ResponseType::Cancel);
            chooser.add_button("Analizar", gtk::ResponseType::Accept);
            chooser.set_default_response(gtk::ResponseType::Accept);
            let _ = chooser.set_current_folder(Some(&gio::File::for_path(glib::home_dir())));
            chooser.connect_response({
                let scan = scan.clone();
                let status = status.clone();
                let parent = parent.clone();
                move |chooser, response| {
                    let file = chooser.file();
                    chooser.close();
                    if response != gtk::ResponseType::Accept {
                        return;
                    }
                    let Some(path) = file.and_then(|file| file.path()) else {
                        status.set_text("Elige una carpeta local.");
                        return;
                    };
                    status.set_text(&format!("Analizando {}…", path.display()));
                    scan.set_sensitive(false);
                    background(
                        {
                            let path = path.clone();
                            move || storage::scan_folder(&path).map_err(|error| error.to_string())
                        },
                        {
                            let scan = scan.clone();
                            let status = status.clone();
                            let parent = parent.clone();
                            move |result| {
                                scan.set_sensitive(true);
                                match result {
                                    Ok(report) => {
                                        status.set_text(&format!(
                                            "{} · {}",
                                            path.display(),
                                            bytes(report.total)
                                        ));
                                        if let Some(parent) = parent.upgrade() {
                                            show_scan(parent.upcast_ref(), path, report);
                                        }
                                    }
                                    Err(error) => status.set_text(&error),
                                }
                            }
                        },
                    );
                }
            });
            chooser.present();
        });

        Self {
            root,
            volumes,
            drives,
        }
    }

    pub fn update(&self, volumes: &[storage::Volume], drives: &[storage::Drive]) {
        clear(&self.volumes);
        for volume in volumes {
            let content = vbox(8);
            content.add_css_class("section-content");
            let header = hbox(10);
            let mount = label(&volume.mount.display().to_string(), "section-title");
            mount.set_hexpand(true);
            mount.set_ellipsize(pango::EllipsizeMode::Middle);
            header.append(&mount);
            header.append(&label(
                &format!("{} / {}", bytes(volume.used), bytes(volume.total)),
                "mono",
            ));
            content.append(&header);
            let bar = gtk::ProgressBar::new();
            bar.set_fraction(fraction(volume.used, volume.total));
            content.append(&bar);
            content.append(&label(
                &format!(
                    "{} disponibles · {} · {}",
                    bytes(volume.available),
                    volume.filesystem,
                    volume.source
                ),
                "muted",
            ));
            self.volumes.append(&frame(&content));
        }
        if volumes.is_empty() {
            self.volumes
                .append(&frame(&empty("No se encontraron particiones locales.")));
        }
        clear(&self.drives);
        for drive in drives {
            let content = hbox(12);
            content.add_css_class("section-content");
            let name = label(&format!("{}  {}", drive.name, drive.model), "");
            name.set_hexpand(true);
            name.set_ellipsize(pango::EllipsizeMode::End);
            content.append(&name);
            content.append(&label(
                if drive.rotational {
                    "HDD"
                } else {
                    "No rotativo"
                },
                "muted",
            ));
            content.append(&label(&bytes(drive.capacity), "mono"));
            self.drives.append(&frame(&content));
        }
        if drives.is_empty() {
            self.drives
                .append(&frame(&empty("No se encontraron discos físicos.")));
        }
    }
}

fn show_scan(parent: &gtk::Window, path: PathBuf, report: storage::FolderScan) {
    let dialog = dialog(parent, "Uso de la carpeta");
    dialog.set_default_size(650, 430);
    let content = dialog.content_area();
    let title = wrapped(&path.display().to_string(), "section-title");
    title.set_selectable(true);
    content.append(&title);
    content.append(&label(
        &format!("{} ocupados · hasta 30 elementos", bytes(report.total)),
        "mono",
    ));
    if report.skipped > 0 {
        content.append(&label(
            &format!("{} entradas ilegibles", report.skipped),
            "muted",
        ));
    }
    let rows = vbox(0);
    for (path, size) in report.children {
        let row = hbox(10);
        row.add_css_class("table-row");
        let name = label(&path.display().to_string(), "");
        name.set_ellipsize(pango::EllipsizeMode::Middle);
        name.set_hexpand(true);
        row.append(&name);
        row.append(&label(&bytes(size), "mono"));
        rows.append(&row);
    }
    if rows.first_child().is_none() {
        rows.append(&empty("La carpeta está vacía."));
    }
    let results = frame(&scroll(&rows));
    results.set_vexpand(true);
    content.append(&results);
    dialog.add_button("Cerrar", gtk::ResponseType::Close);
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.present();
}

pub fn cleanup(window: &gtk::ApplicationWindow) -> gtk::Box {
    let root = page("Limpieza");
    let rows = vbox(12);
    for kind in cleaner::Kind::ALL {
        let content = hbox(12);
        content.add_css_class("section-content");
        let info = vbox(5);
        info.set_hexpand(true);
        info.append(&label(kind.title(), "section-title"));
        info.append(&wrapped(kind.description(), "muted"));
        let status = wrapped("", "mono");
        status.set_visible(false);
        info.append(&status);
        content.append(&info);
        let review = button("Revisar…");
        review.set_valign(gtk::Align::Center);
        content.append(&review);
        rows.append(&frame(&content));

        let parent = window.downgrade();
        review.connect_clicked(move |review| {
            status.set_visible(true);
            status.set_text("Analizando…");
            review.set_sensitive(false);
            let cache = glib::user_cache_dir();
            let data = glib::user_data_dir();
            background::<cleaner::Preview>(move || Ok(cleaner::preview(kind, &cache, &data)), {
                let status = status.clone();
                let review = review.clone();
                let parent = parent.clone();
                move |result| {
                    let preview = match result {
                        Ok(preview) => preview,
                        Err(error) => {
                            status.set_text(&error);
                            review.set_sensitive(true);
                            return;
                        }
                    };
                    status.set_text(&format!(
                        "{} elementos · {} estimados{}",
                        preview.report.items,
                        bytes(preview.report.bytes),
                        skipped(preview.report.skipped)
                    ));
                    let Some(window) = parent.upgrade() else {
                        return;
                    };
                    if preview.report.items == 0 {
                        review.set_sensitive(true);
                        return;
                    }
                    let action = if preview.kind == cleaner::Kind::Trash {
                        "Vaciar papelera"
                    } else {
                        "Borrar caché"
                    };
                    let message = vbox(8);
                    message.append(&wrapped(
                        &format!(
                            "Se borrarán de forma permanente los elementos revisados de {}.",
                            kind.title()
                        ),
                        "",
                    ));
                    message.append(&label(
                        &format!(
                            "{} elementos · {} recuperables estimados",
                            preview.report.items,
                            bytes(preview.report.bytes)
                        ),
                        "mono",
                    ));
                    confirmation(
                        window.upcast_ref(),
                        action,
                        &message,
                        action,
                        move |accepted| {
                            if !accepted {
                                review.set_sensitive(true);
                                return;
                            }
                            status.set_text("Limpiando…");
                            background(
                                move || Ok(cleaner::apply(&[preview])),
                                move |result| {
                                    review.set_sensitive(true);
                                    match result {
                                        Ok(report) => status.set_text(&format!(
                                            "{} eliminados · {} recuperados aprox.{}",
                                            report.items,
                                            bytes(report.bytes),
                                            skipped(report.skipped)
                                        )),
                                        Err(error) => status.set_text(&error),
                                    }
                                },
                            );
                        },
                    );
                }
            });
        });
    }
    root.append(&scroll(&rows));
    root
}

fn skipped(count: usize) -> String {
    if count == 0 {
        String::new()
    } else {
        format!(" · {count} omitidos")
    }
}

pub struct InstalledPage {
    pub root: gtk::Box,
    pub refresh: gtk::Button,
}

pub fn installed(window: &gtk::ApplicationWindow) -> InstalledPage {
    let root = page("Aplicaciones instaladas");
    let toolbar = hbox(10);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Buscar nombre o identificador"));
    search.set_hexpand(true);
    toolbar.append(&search);
    let refresh = button("Actualizar");
    toolbar.append(&refresh);
    let review = button("Revisar desinstalación…");
    review.set_sensitive(false);
    toolbar.append(&review);
    root.append(&toolbar);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.set_activate_on_single_click(false);
    list.set_placeholder(Some(&empty("No hay aplicaciones para mostrar.")));
    root.append(&frame(&scroll(&list)));
    let status = wrapped("", "muted");
    root.append(&status);

    let entries = Rc::new(RefCell::new(Vec::<packages::Installed>::new()));
    list.set_filter_func({
        let search = search.downgrade();
        let entries = entries.clone();
        move |row| {
            search.upgrade().is_some_and(|search| {
                let filter = search.text().trim().to_lowercase();
                filter.is_empty()
                    || entries
                        .borrow()
                        .get(row.index() as usize)
                        .is_some_and(|entry| {
                            entry.name.to_lowercase().contains(&filter)
                                || entry.source.id().to_lowercase().contains(&filter)
                        })
            })
        }
    });
    search.connect_search_changed({
        let list = list.downgrade();
        move |_| {
            if let Some(list) = list.upgrade() {
                list.unselect_all();
                list.invalidate_filter();
            }
        }
    });
    list.connect_row_selected({
        let review = review.downgrade();
        let entries = entries.clone();
        move |_, row| {
            if let Some(review) = review.upgrade() {
                review.set_sensitive(
                    row.and_then(|row| {
                        entries
                            .borrow()
                            .get(row.index() as usize)
                            .map(|item| !item.protected)
                    })
                    .unwrap_or(false),
                );
            }
        }
    });

    refresh.connect_clicked({
        let list = list.clone();
        let status = status.clone();
        let entries = entries.clone();
        let review = review.downgrade();
        move |refresh| {
            refresh.set_sensitive(false);
            list.set_sensitive(false);
            list.unselect_all();
            if let Some(review) = review.upgrade() {
                review.set_sensitive(false);
            }
            status.set_text("Leyendo aplicaciones instaladas…");
            background::<packages::Inventory>(|| Ok(packages::inventory()), {
                let list = list.clone();
                let status = status.clone();
                let refresh = refresh.clone();
                let entries = entries.clone();
                move |result| {
                    refresh.set_sensitive(true);
                    list.set_sensitive(true);
                    match result {
                        Ok(inventory) => {
                            while let Some(row) = list.row_at_index(0) {
                                list.remove(&row);
                            }
                            *entries.borrow_mut() = inventory.entries;
                            // Appending invokes the filter synchronously.
                            let items = entries.borrow();
                            for item in items.iter() {
                                list.append(&app_row(item));
                            }
                            let count = items.len();
                            let message = if inventory.issues.is_empty() {
                                format!("{count} aplicaciones")
                            } else {
                                format!("{count} aplicaciones · {}", inventory.issues.join(" · "))
                            };
                            status.set_text(&message);
                        }
                        Err(error) => status.set_text(&error),
                    }
                }
            });
        }
    });

    review.connect_clicked({
        let parent = window.downgrade();
        let refresh = refresh.downgrade();
        let list = list.clone();
        move |review| {
            let (Some(window), Some(refresh), Some(row)) =
                (parent.upgrade(), refresh.upgrade(), list.selected_row())
            else {
                return;
            };
            let Some(package) = entries.borrow().get(row.index() as usize).cloned() else {
                return;
            };
            if package.protected {
                return;
            }
            refresh.set_sensitive(false);
            review.set_sensitive(false);
            list.set_sensitive(false);
            status.set_text("Preparando la revisión…");
            let name = package.name.clone();
            background::<packages::RemovalPlan>(move || packages::prepare(&package), {
                let parent = window.downgrade();
                let status = status.clone();
                let review = review.clone();
                let list = list.clone();
                move |result| {
                    let plan = match result {
                        Ok(plan) => plan,
                        Err(error) => {
                            unlock(&refresh, &review, &list);
                            status.set_text(&error);
                            return;
                        }
                    };
                    let Some(window) = parent.upgrade() else {
                        std::thread::spawn(move || plan.cancel());
                        return;
                    };
                    let content = vbox(10);
                    content.append(&wrapped(&name, "section-title"));
                    let changes = vbox(6);
                    for change in &plan.changes {
                        changes.append(&wrapped(change, "mono"));
                    }
                    let scroller = scroll(&changes);
                    scroller.set_max_content_height(290);
                    scroller.set_propagate_natural_height(true);
                    content.append(&scroller);
                    confirmation(
                        window.upcast_ref(),
                        "Revisar desinstalación",
                        &content,
                        "Desinstalar",
                        move |accepted| {
                            if !accepted {
                                std::thread::spawn(move || plan.cancel());
                                unlock(&refresh, &review, &list);
                                status.set_text("Desinstalación cancelada.");
                                return;
                            }
                            status.set_text("Desinstalando…");
                            background(
                                move || plan.apply(),
                                move |result| {
                                    unlock(&refresh, &review, &list);
                                    if let Err(error) = result {
                                        status.set_text(&error);
                                    } else {
                                        refresh.emit_clicked();
                                    }
                                },
                            );
                        },
                    );
                }
            });
        }
    });

    InstalledPage { root, refresh }
}

fn unlock(refresh: &gtk::Button, review: &gtk::Button, list: &gtk::ListBox) {
    refresh.set_sensitive(true);
    list.set_sensitive(true);
    review.set_sensitive(list.selected_row().is_some());
}

fn app_row(entry: &packages::Installed) -> gtk::Box {
    let row = hbox(12);
    row.add_css_class("table-row");
    let app = vbox(3);
    app.set_hexpand(true);
    let name = label(&entry.name, "");
    name.set_ellipsize(pango::EllipsizeMode::End);
    app.append(&name);
    let id = label(entry.source.id(), "muted mono");
    id.set_ellipsize(pango::EllipsizeMode::Middle);
    app.append(&id);
    row.append(&app);
    let metadata = vbox(3);
    let source = label(&entry.source.label(), "");
    source.set_xalign(1.);
    metadata.append(&source);
    let version = label(
        if entry.protected {
            "Protegida"
        } else {
            &entry.version
        },
        "mono",
    );
    version.set_xalign(1.);
    metadata.append(&version);
    row.append(&metadata);
    row
}

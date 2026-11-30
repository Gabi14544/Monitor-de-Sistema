//! Native package inventory and explicit, previewed removal transactions.
use gtk::{gio, glib, prelude::*};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const APTKIT: &str = "org.aptkit";
const APT_PATH: &str = "/org/aptkit";
const APT_TRANSACTION: &str = "org.aptkit.transaction";
const DPKG_STATUS: &str = "/var/lib/dpkg/status";

#[derive(Clone)]
pub enum Source {
    Apt(String),
    Flatpak {
        reference: String,
        installation: String,
    },
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Self::Apt(_) => "APT · Sistema".into(),
            Self::Flatpak { installation, .. } => match installation.as_str() {
                "user" => "Flatpak · Usuario".into(),
                "system" => "Flatpak · Sistema".into(),
                _ => format!("Flatpak · {installation}"),
            },
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Apt(name) => name,
            Self::Flatpak { reference, .. } => reference,
        }
    }
}

#[derive(Clone)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub source: Source,
    pub protected: bool,
}

pub struct Inventory {
    pub entries: Vec<Installed>,
    pub issues: Vec<String>,
}

struct DebianPackage {
    version: String,
    protected: bool,
}

fn command(file: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(file)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("{file}: {err}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(if message.is_empty() {
        format!("{file}: {}", output.status)
    } else {
        message
    })
}

fn valid_deb_name(name: &str) -> bool {
    let (package, arch) = name
        .split_once(':')
        .map_or((name, None), |(name, arch)| (name, Some(arch)));
    package
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && package.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"+.-".contains(&byte)
        })
        && arch.is_none_or(|arch| {
            !arch.is_empty()
                && arch
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

fn debian_packages() -> Result<BTreeMap<String, DebianPackage>, String> {
    const FIELDS: &str = "-f=${binary:Package}\t${Version}\t${db:Status-Status}\t${Essential}\t${Protected}\t${Priority}\n";
    let rows = command("dpkg-query", &["-W", FIELDS])?;
    Ok(rows
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let (name, version, status, essential, protected, priority) = (
                parts.next()?,
                parts.next()?,
                parts.next()?,
                parts.next()?,
                parts.next()?,
                parts.next()?,
            );
            if status != "installed" || !valid_deb_name(name) {
                return None;
            }
            let base = name.split(':').next()?;
            let protected = essential == "yes"
                || protected == "yes"
                || matches!(priority, "required" | "important")
                || base.starts_with("mint-meta-")
                || matches!(
                    base,
                    "cinnamon" | "cinnamon-session" | "lightdm" | "aptkit" | "monitor-de-sistema"
                );
            Some((
                name.into(),
                DebianPackage {
                    version: version.into(),
                    protected,
                },
            ))
        })
        .collect())
}

fn desktop_packages() -> Result<Vec<Installed>, String> {
    let installed = debian_packages()?;
    let files = command("dpkg-query", &["-S", "/usr/share/applications/*.desktop"])?;
    let mut result = BTreeMap::<_, (bool, Installed)>::new();
    for line in files.lines() {
        let Some((owners, file)) = line.split_once(": ") else {
            continue;
        };
        let Some(info) = gio::DesktopAppInfo::from_filename(file).filter(|item| item.should_show())
        else {
            continue;
        };
        for owner in owners.split(", ") {
            if let Some(package) = installed.get(owner) {
                let base = owner.split(':').next().unwrap_or(owner);
                let primary = Path::new(file)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(|stem| stem.rsplit('.').next())
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(base));
                if result
                    .get(owner)
                    .is_none_or(|(chosen, _)| primary && !chosen)
                {
                    result.insert(
                        owner,
                        (
                            primary,
                            Installed {
                                name: info.display_name().to_string(),
                                version: package.version.clone(),
                                source: Source::Apt(owner.into()),
                                protected: package.protected,
                            },
                        ),
                    );
                }
            }
        }
    }
    Ok(result.into_values().map(|(_, package)| package).collect())
}

fn valid_ref(reference: &str) -> bool {
    let mut parts = reference.split('/');
    let (Some("app"), Some(id), Some(arch), Some(branch), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    id.contains('.')
        && [id, arch, branch].into_iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
}

fn flatpak_scope(installation: &str) -> String {
    match installation {
        "user" => "--user".into(),
        "system" => "--system".into(),
        _ => format!("--installation={installation}"),
    }
}

fn flatpaks(installation: Option<&str>) -> Result<Vec<Installed>, String> {
    let mut args = vec![
        "list",
        "--app",
        "--columns=ref:full,installation:full,version:full,name:full",
    ];
    let scope = installation.map(flatpak_scope);
    if let Some(scope) = &scope {
        args.push(scope);
    }
    let rows = command("flatpak", &args)?;
    Ok(rows
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            let (reference, installation, version, name) = (
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            );
            let reference = if reference.starts_with("app/") {
                reference.into()
            } else {
                format!("app/{reference}")
            };
            if !valid_ref(&reference) || installation.is_empty() {
                return None;
            }
            Some(Installed {
                name: name.into(),
                version: version.into(),
                source: Source::Flatpak {
                    reference,
                    installation: installation.into(),
                },
                protected: false,
            })
        })
        .collect())
}

pub fn inventory() -> Inventory {
    let mut entries = Vec::new();
    let mut issues = Vec::new();
    let mut collect = |source: &str, result: Result<Vec<Installed>, String>| match result {
        Ok(mut items) => entries.append(&mut items),
        Err(error) => issues.push(format!("{source}: {error}")),
    };
    collect("APT", desktop_packages());
    match flatpaks(None) {
        Ok(items) => collect("Flatpak", Ok(items)),
        Err(_) => {
            collect("Flatpak de usuario", flatpaks(Some("user")));
            collect("Flatpak de sistema", flatpaks(Some("system")));
        }
    }
    entries.sort_by_key(|item| item.name.to_lowercase());
    Inventory { entries, issues }
}

pub struct RemovalPlan {
    pub changes: Vec<String>,
    operation: Operation,
}

enum Operation {
    Apt(AptTransaction),
    Flatpak {
        reference: String,
        installation: String,
    },
}

impl RemovalPlan {
    pub fn cancel(self) {
        if let Operation::Apt(transaction) = self.operation {
            transaction.cancel();
        }
    }

    pub fn apply(self) -> Result<(), String> {
        match self.operation {
            Operation::Apt(transaction) => transaction.apply(),
            Operation::Flatpak {
                reference,
                installation,
            } => {
                if !flatpaks(Some(&installation))?.iter().any(|item| {
                    matches!(&item.source, Source::Flatpak {
                    reference: current, installation: scope,
                } if current == &reference && scope == &installation)
                }) {
                    return Err(
                        "La instalación cambió. Actualiza la lista y vuelve a revisar los cambios."
                            .into(),
                    );
                }
                let scope = flatpak_scope(&installation);
                command(
                    "flatpak",
                    &[
                        "uninstall",
                        "--app",
                        &scope,
                        "--no-related",
                        "--assumeyes",
                        "--",
                        &reference,
                    ],
                )?;
                Ok(())
            }
        }
    }
}

pub fn prepare(package: &Installed) -> Result<RemovalPlan, String> {
    if package.protected {
        return Err("Este paquete está protegido.".into());
    }
    match &package.source {
        Source::Apt(name) => AptTransaction::prepare(name),
        Source::Flatpak {
            reference,
            installation,
        } if valid_ref(reference) => Ok(RemovalPlan {
            changes: vec![
                format!("Quitar {reference} ({})", package.source.label()),
                "Conservar los datos de la aplicación y los componentes compartidos.".into(),
            ],
            operation: Operation::Flatpak {
                reference: reference.clone(),
                installation: installation.clone(),
            },
        }),
        _ => Err("La referencia de instalación es inválida.".into()),
    }
}

#[derive(Eq, PartialEq)]
struct IndexStamp {
    inode: u64,
    size: u64,
    seconds: i64,
    nanos: i64,
}

impl IndexStamp {
    fn read() -> Result<Self, String> {
        let status = fs::metadata(Path::new(DPKG_STATUS)).map_err(|err| err.to_string())?;
        Ok(Self {
            inode: status.ino(),
            size: status.len(),
            seconds: status.mtime(),
            nanos: status.mtime_nsec(),
        })
    }
}

struct AptTransaction {
    bus: gio::DBusConnection,
    path: String,
    stamp: IndexStamp,
}

impl AptTransaction {
    fn prepare(name: &str) -> Result<RemovalPlan, String> {
        let stamp = IndexStamp::read()?;
        let installed = debian_packages()?;
        if installed.get(name).is_none_or(|package| package.protected) {
            return Err("El paquete cambió o está protegido. Actualiza la lista.".into());
        }
        let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .map_err(|err| format!("AptKit no está accesible: {err}"))?;
        let response = bus
            .call_sync(
                Some(APTKIT),
                APT_PATH,
                APTKIT,
                "RemovePackages",
                Some(&(vec![name],).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                60_000,
                gio::Cancellable::NONE,
            )
            .map_err(|err| format!("AptKit no pudo iniciar la transacción: {err}"))?;
        let (path,) = response
            .get::<(String,)>()
            .ok_or("AptKit devolvió una transacción inválida.")?;
        let transaction = Self { bus, path, stamp };
        match transaction.preview(name, &installed) {
            Ok(changes) => Ok(RemovalPlan {
                changes,
                operation: Operation::Apt(transaction),
            }),
            Err(error) => {
                transaction.cancel();
                Err(error)
            }
        }
    }

    fn preview(
        &self,
        name: &str,
        installed: &BTreeMap<String, DebianPackage>,
    ) -> Result<Vec<String>, String> {
        self.call("Simulate", 90_000, gio::DBusCallFlags::NONE)?;
        let changes = self.property("Dependencies")?;
        if changes.n_children() != 7 {
            return Err("AptKit devolvió dependencias en un formato desconocido.".into());
        }
        let mut removals = BTreeSet::from([name.to_owned()]);
        for index in 0..6 {
            let names = changes
                .try_child_get::<Vec<String>>(index)
                .map_err(|_| "AptKit devolvió dependencias en un formato desconocido.")?
                .ok_or("AptKit devolvió dependencias incompletas.")?;
            if index == 2 {
                removals.extend(names);
            } else if !names.is_empty() {
                return Err("APT requiere cambios adicionales. Revisa esta operación en el gestor de software de Mint.".into());
            }
        }
        for removal in &removals {
            let base = removal.split(':').next().unwrap_or(removal);
            let mut matches = installed
                .iter()
                .filter(|(name, _)| {
                    if removal.contains(':') {
                        *name == removal
                    } else {
                        name.split(':').next() == Some(base)
                    }
                })
                .peekable();
            if !valid_deb_name(removal)
                || matches.peek().is_none()
                || matches.any(|(_, package)| package.protected)
            {
                return Err(format!(
                    "APT propone quitar un paquete protegido o desconocido ({removal})."
                ));
            }
        }
        if self.stamp != IndexStamp::read()? {
            return Err(
                "El índice APT cambió durante la revisión. Vuelve a revisar los cambios.".into(),
            );
        }
        Ok(removals
            .into_iter()
            .map(|name| format!("Quitar {name}"))
            .collect())
    }

    fn apply(self) -> Result<(), String> {
        if self.stamp != IndexStamp::read()? {
            self.cancel();
            return Err("El índice APT cambió. Vuelve a revisar los cambios.".into());
        }
        if let Err(error) = self.call(
            "Run",
            180_000,
            gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION,
        ) {
            self.cancel();
            return Err(error);
        }
        let started = Instant::now();
        loop {
            match self.property("ExitState")?.get::<String>().as_deref() {
                Some("exit-success") => return Ok(()),
                Some("exit-cancelled") => return Err("AptKit canceló la transacción.".into()),
                Some("exit-unfinished") if started.elapsed() < Duration::from_secs(900) => {
                    std::thread::sleep(Duration::from_millis(400));
                }
                Some("exit-unfinished") => {
                    return Err(
                        "AptKit sigue ejecutando la transacción. Consulta el gestor de software."
                            .into(),
                    );
                }
                _ => {
                    let detail = self
                        .property("Error")
                        .ok()
                        .and_then(|value| value.get::<(String, String)>())
                        .map(|(_, description)| description)
                        .filter(|message| !message.is_empty());
                    return Err(detail.unwrap_or_else(|| "AptKit informó un error.".into()));
                }
            }
        }
    }

    fn cancel(&self) {
        let _ = self.call("Cancel", 10_000, gio::DBusCallFlags::NONE);
    }

    fn property(&self, name: &str) -> Result<glib::Variant, String> {
        self.bus
            .call_sync(
                Some(APTKIT),
                &self.path,
                "org.freedesktop.DBus.Properties",
                "Get",
                Some(&(APT_TRANSACTION, name).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                10_000,
                gio::Cancellable::NONE,
            )
            .map_err(|err| err.to_string())?
            .get::<(glib::Variant,)>()
            .map(|(value,)| value)
            .ok_or_else(|| "AptKit devolvió una propiedad inválida.".into())
    }

    fn call(&self, method: &str, timeout: i32, flags: gio::DBusCallFlags) -> Result<(), String> {
        self.bus
            .call_sync(
                Some(APTKIT),
                &self.path,
                APT_TRANSACTION,
                method,
                None,
                None,
                flags,
                timeout,
                gio::Cancellable::NONE,
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_selectors_accept_exact_names_only() {
        assert!(valid_deb_name("libgtk-4-1:amd64"));
        assert!(!valid_deb_name("-x"));
        assert!(!valid_deb_name("mint-*"));
        assert!(valid_ref("app/org.mozilla.firefox/x86_64/stable"));
        assert!(!valid_ref("app/org.mozilla.firefox/x86_64/*"));
    }
}

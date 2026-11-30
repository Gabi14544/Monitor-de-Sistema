# Monitor de sistema

Aplicación de escritorio para Linux Mint 22.3 con Cinnamon. Usa Rust y GTK 4, con fondo negro, contornos blancos y gráficos monocromáticos.

- **Panel.** CPU total y por núcleo, RAM, swap, uso de la partición `/` y los procesos con mayor consumo de memoria. CPU y RAM se actualizan cada dos segundos.
- **Procesos.** Búsqueda, orden por columnas, memoria residente (RSS), detalles y cierre con confirmación de procesos del propio usuario. La vista por aplicación agrupa procesos por ámbito de escritorio o ejecutable del mismo usuario y mide la PSS a pedido cuando Linux permite leerla.
- **Almacenamiento.** Capacidad de particiones locales y discos físicos. El análisis bajo demanda de una carpeta muestra sus elementos de mayor tamaño.
- **Limpieza.** Revisa cachés de miniaturas, cachés gráficas de Mesa y la papelera personal. La app muestra una estimación y pide confirmación antes de borrar los elementos revisados.
- **Aplicaciones.** Inventario de aplicaciones de escritorio APT y Flatpak. La desinstalación en Mint usa AptKit y la autorización del sistema. En Flatpak se revisa la referencia y el alcance de la instalación, y se conservan los datos de usuario.

## Compilar en Mint

Requisitos de desarrollo en Linux Mint 22.x o Ubuntu 24.04 amd64:

```bash
sudo apt install build-essential pkg-config libgtk-4-dev
```

Instala Rust con [rustup](https://rustup.rs/) y ejecuta desde la carpeta del repositorio:

```bash
cargo run --locked
cargo test --locked
```

La aplicación usa Cairo por defecto. Actualiza los procesos cada cuatro segundos y los discos cada diez. El muestreo se pausa al minimizar la ventana o al abrir Limpieza o Aplicaciones.

## Paquete para Mint

En Linux Mint 22.x o Ubuntu 24.04 amd64:

```bash
./scripts/package-deb.sh
sudo apt install ./dist/monitor-de-sistema_0.1.1_amd64.deb
```

Después abre **Monitor de sistema** desde el menú de Cinnamon. La pantalla de aplicaciones Flatpak requiere `flatpak`. El servicio `org.aptkit` debe estar disponible para gestionar aplicaciones APT.

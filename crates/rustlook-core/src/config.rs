// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuración de la aplicación.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Configuración general (`~/.config/rustlook/config.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub api: ApiConfig,
    /// Aplicaciones OAuth registradas en Google y Microsoft.
    pub oauth: OAuthConfig,
    pub mail: MailConfig,
    pub reading: ReadingConfig,
    pub threads: ThreadsConfig,
    pub compose: ComposeConfig,
    pub notifications: NotificationConfig,
    pub calendar: CalendarConfig,
    pub tasks: TasksConfig,
    pub autoreply: AutoReplyConfig,
    pub labels: LabelsConfig,
    pub spam: SpamConfig,
    pub archive: ArchiveConfig,
    pub import: ImportConfig,
    pub send_later: SendLaterConfig,
    pub follow_up: FollowUpConfig,
    pub appearance: AppearanceConfig,
    pub view: ViewConfig,
    pub feeds: FeedsConfig,
}

/// Aspecto: tema, densidad y letra (Preferencias → Apariencia).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: Theme,
    pub density: Density,
    /// Familia de la letra de la interfaz. Vacía: la del sistema.
    pub font_family: String,
    /// Tamaño de la letra, en % del tamaño del sistema.
    pub font_scale: u32,
    /// Texto plano de los mensajes con letra de ancho fijo.
    pub monospace_plain: bool,
    /// Oscurecer los mensajes HTML cuando el tema es oscuro.
    pub dark_messages: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            density: Density::Normal,
            font_family: String::new(),
            font_scale: 100,
            monospace_plain: false,
            dark_messages: true,
        }
    }
}

/// Tema de colores.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// El que diga el escritorio (GNOME: estilo claro u oscuro).
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "Del sistema",
            Theme::Light => "Claro",
            Theme::Dark => "Oscuro",
        }
    }
}

/// Espacio entre filas y controles (como la densidad de Thunderbird).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Touch,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::Compact, Density::Normal, Density::Touch];

    pub fn label(self) -> &'static str {
        match self {
            Density::Compact => "Compacta",
            Density::Normal => "Normal",
            Density::Touch => "Táctil (amplia)",
        }
    }
}

/// Aspecto de la ventana principal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewConfig {
    pub layout: Layout,
}

/// Distribución de los paneles de correo (como en Thunderbird).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// Carpetas a la izquierda; lista arriba y mensaje debajo.
    Classic,
    /// Carpetas y lista arriba; mensaje debajo, a todo lo ancho.
    Wide,
    /// Tres columnas: carpetas, lista y mensaje.
    #[default]
    Vertical,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Classic, Layout::Wide, Layout::Vertical];

    pub fn label(self) -> &'static str {
        match self {
            Layout::Classic => "Clásica",
            Layout::Wide => "Ancha",
            Layout::Vertical => "Vertical (tres columnas)",
        }
    }
}

/// Sincronización del correo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailConfig {
    /// Minutos entre sincronizaciones automáticas (0 = solo a mano).
    pub sync_minutes: u32,
    /// Correo nuevo al instante (IMAP IDLE).
    pub idle: bool,
    /// Mensajes que se muestran por carpeta o búsqueda.
    pub page_size: u32,
}

impl Default for MailConfig {
    fn default() -> Self {
        Self { sync_minutes: 5, idle: true, page_size: 200 }
    }
}

/// Lectura de mensajes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadingConfig {
    /// Marcar como leído al abrir.
    pub mark_read_on_open: bool,
    /// Mostrar la versión HTML si la hay (si no, el texto).
    pub prefer_html: bool,
    /// Cargar imágenes remotas (permite saber al remitente que se abrió el correo).
    pub remote_images: bool,
}

impl Default for ReadingConfig {
    fn default() -> Self {
        Self { mark_read_on_open: true, prefer_html: true, remote_images: false }
    }
}

/// Hilos de conversación.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThreadsConfig {
    /// Agrupar la lista de mensajes por conversación.
    pub enabled: bool,
    /// Unir también los mensajes con el mismo asunto aunque no traigan cabeceras de hilo.
    pub by_subject: bool,
    /// Mostrar en la conversación los mensajes de otras carpetas (p. ej. Enviados).
    pub other_folders: bool,
    /// Orden de la conversación en el lector: el más reciente arriba.
    pub newest_first: bool,
    /// Vista anidada: cada hilo se despliega en la lista como árbol de respuestas.
    pub nested: bool,
    /// Hilos desplegados al abrir la carpeta.
    pub expanded: bool,
}

impl Default for ThreadsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            by_subject: false,
            other_folders: true,
            newest_first: false,
            nested: true,
            expanded: false,
        }
    }
}

/// Redacción.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComposeConfig {
    /// Segundos entre guardados automáticos del borrador (0 = no guardar solo).
    pub autosave_seconds: u32,
    /// Contactos sugeridos al escribir destinatarios.
    pub suggestions: u32,
}

impl Default for ComposeConfig {
    fn default() -> Self {
        Self { autosave_seconds: 30, suggestions: 6 }
    }
}

/// Avisos de correo nuevo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    pub enabled: bool,
    /// Solo si la ventana no está activa.
    pub only_when_inactive: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self { enabled: true, only_when_inactive: true }
    }
}

/// Calendario y contactos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarConfig {
    /// Minutos entre sincronizaciones CalDAV/CardDAV/Graph (0 = solo a mano).
    pub sync_minutes: u32,
    /// Días que muestra la agenda a partir del seleccionado.
    pub agenda_days: u32,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self { sync_minutes: 5, agenda_days: 7 }
    }
}

/// Orden de la lista de tareas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSort {
    /// Primero las que vencen antes; las que no tienen fecha, al final.
    #[default]
    Due,
    /// Primero las de prioridad alta.
    Priority,
    /// Por título.
    Title,
}

/// Tareas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TasksConfig {
    /// Mostrar también las tareas hechas o canceladas.
    pub show_completed: bool,
    /// Mostrar en la agenda las tareas con fecha límite.
    pub show_in_calendar: bool,
    pub sort: TaskSort,
    /// Prioridad de las tareas nuevas (0 sin prioridad, 1 alta, 5 media, 9 baja).
    pub default_priority: u8,
    /// Avisar cuando vence una tarea.
    pub notify_due: bool,
    /// Borrar las tareas hechas hace más de estos días (0 = no borrarlas nunca).
    pub purge_completed_days: u32,
}

impl Default for TasksConfig {
    fn default() -> Self {
        Self {
            show_completed: false,
            show_in_calendar: true,
            sort: TaskSort::Due,
            default_priority: 0,
            notify_due: true,
            purge_completed_days: 0,
        }
    }
}

/// Respuesta automática local (cuentas IMAP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoReplyConfig {
    /// Días antes de volver a contestar al mismo remitente.
    pub repeat_days: u32,
}

impl Default for AutoReplyConfig {
    fn default() -> Self {
        Self { repeat_days: 4 }
    }
}

/// Etiquetas y carpetas virtuales.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabelsConfig {
    /// Guardar las etiquetas en el servidor como palabras clave IMAP (las ven
    /// Thunderbird y otros programas). Si no, solo quedan en este equipo.
    pub sync_to_server: bool,
    /// Mostrar las etiquetas de cada mensaje en la lista.
    pub show_in_list: bool,
    /// Mostrar las carpetas virtuales en la barra lateral.
    pub show_virtual_folders: bool,
    /// Contar los no leídos de cada carpeta virtual.
    pub virtual_unread_counts: bool,
}

impl Default for LabelsConfig {
    fn default() -> Self {
        Self {
            sync_to_server: true,
            show_in_list: true,
            show_virtual_folders: true,
            virtual_unread_counts: true,
        }
    }
}

/// Filtro de correo no deseado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpamConfig {
    /// Mirar el correo nuevo de la bandeja de entrada.
    pub enabled: bool,
    /// Puntuación (0-100) a partir de la que es spam.
    pub threshold: u32,
    /// Mensajes de cada clase que hay que marcar antes de que el filtro decida.
    pub min_trained: u32,
    /// Hacer caso a la marca del servidor (`X-Spam-Flag: YES`).
    pub trust_server: bool,
    /// Marcar como leído lo que se aparta a Correo no deseado.
    pub mark_read: bool,
}

impl Default for SpamConfig {
    fn default() -> Self {
        Self { enabled: true, threshold: 90, min_trained: 10, trust_server: true, mark_read: false }
    }
}

/// Cómo se reparte el archivo en subcarpetas (como Thunderbird).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveGranularity {
    /// Todo en la carpeta de archivo.
    Single,
    /// Una subcarpeta por año (`Archivo/2025`).
    #[default]
    Yearly,
    /// Por año y mes (`Archivo/2025/2025-03`).
    Monthly,
}

/// Archivo de mensajes: el botón Archivar y el archivado automático por fecha.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveConfig {
    /// Subcarpetas por fecha del mensaje (vale también para el botón Archivar).
    pub granularity: ArchiveGranularity,
    /// Archivar solo lo antiguo cada vez que se sincroniza.
    pub auto: bool,
    /// Días de antigüedad a partir de los que se archiva.
    pub older_than_days: u32,
    /// Carpetas que se revisan: bandeja de entrada, enviados y las tuyas (sin rol).
    pub inbox: bool,
    pub sent: bool,
    pub other_folders: bool,
    /// No archivar lo que está sin leer.
    pub keep_unread: bool,
    /// No archivar lo destacado.
    pub keep_flagged: bool,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            granularity: ArchiveGranularity::Yearly,
            auto: false,
            older_than_days: 180,
            inbox: true,
            sent: false,
            other_folders: false,
            keep_unread: true,
            keep_flagged: true,
        }
    }
}

/// Importar correo de Thunderbird (mbox) y Outlook (PST).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportConfig {
    /// Carpeta de la cuenta bajo la que se crea lo importado (vacío: en la raíz).
    pub root_folder: String,
    /// No volver a subir mensajes cuyo Message-ID ya está en la cuenta.
    pub skip_duplicates: bool,
    /// Conservar leído, respondido, destacado y las etiquetas de Thunderbird.
    pub keep_flags: bool,
    /// Saltar los mensajes borrados que el programa de origen aún no había compactado.
    pub skip_deleted: bool,
    /// Programa que convierte PST a mbox (paquete pst-utils).
    pub readpst: String,
}

impl Default for ImportConfig {
    fn default() -> Self {
        Self {
            root_folder: "Importado".into(),
            skip_duplicates: true,
            keep_flags: true,
            skip_deleted: true,
            readpst: "readpst".into(),
        }
    }
}

/// Enviar más tarde (y deshacer el envío).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SendLaterConfig {
    /// Segundos para poder deshacer un envío (0 = se envía al momento).
    pub undo_seconds: u32,
    /// Hora (0-23) de los atajos «mañana por la mañana» y «el lunes».
    pub morning_hour: u32,
    /// Hora (0-23) del atajo «esta tarde».
    pub afternoon_hour: u32,
    /// Reintentos si falla un envío programado antes de darlo por fallido.
    pub max_attempts: u32,
    /// Avisar con una notificación cuando sale (o falla) un envío programado.
    pub notify: bool,
}

impl Default for SendLaterConfig {
    fn default() -> Self {
        Self { undo_seconds: 0, morning_hour: 8, afternoon_hour: 16, max_attempts: 5, notify: true }
    }
}

/// Recordatorios de seguimiento («avísame si no contestan»).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FollowUpConfig {
    /// Días que propone el redactor.
    pub default_days: u32,
    /// Marcar con estrella el mensaje enviado cuando vence sin respuesta.
    pub flag_when_due: bool,
    /// Notificación de escritorio cuando vence.
    pub notify: bool,
    /// Días que se guardan los seguimientos ya contestados o quitados.
    pub keep_done_days: u32,
}

impl Default for FollowUpConfig {
    fn default() -> Self {
        Self { default_days: 3, flag_when_due: true, notify: true, keep_done_days: 30 }
    }
}

/// Cómo se abre una noticia.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedOpen {
    /// El resumen o contenido que trae el canal (sin JavaScript).
    #[default]
    Summary,
    /// La página web de la noticia.
    WebPage,
}

/// Noticias (RSS/Atom).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedsConfig {
    /// Minutos entre comprobaciones (0 = solo a mano). Cada canal puede tener los suyos.
    pub update_minutes: u32,
    /// Comprobar los canales al arrancar.
    pub check_on_start: bool,
    /// Días que se guardan las noticias (0 = siempre). Las destacadas no caducan.
    pub keep_days: u32,
    /// No caducar las que no se han leído.
    pub keep_unread: bool,
    /// Noticias como mucho por canal (0 = sin límite). Las destacadas no cuentan.
    pub max_items: u32,
    pub open_as: FeedOpen,
    /// Cargar las imágenes de las noticias.
    pub remote_images: bool,
    /// Marcar como leída al abrir.
    pub mark_read_on_open: bool,
    /// Aviso del escritorio cuando llegan noticias.
    pub notify: bool,
}

impl Default for FeedsConfig {
    fn default() -> Self {
        Self {
            update_minutes: 100,
            check_on_start: true,
            keep_days: 0,
            keep_unread: true,
            max_items: 500,
            open_as: FeedOpen::Summary,
            remote_images: true,
            mark_read_on_open: true,
            notify: false,
        }
    }
}

impl Config {
    /// Corrige valores fuera de rango (p. ej. editados a mano).
    pub fn clamped(mut self) -> Self {
        self.mail.sync_minutes = self.mail.sync_minutes.min(24 * 60);
        self.mail.page_size = self.mail.page_size.clamp(50, 5000);
        self.compose.autosave_seconds = self.compose.autosave_seconds.min(600);
        self.compose.suggestions = self.compose.suggestions.clamp(1, 20);
        self.calendar.sync_minutes = self.calendar.sync_minutes.min(24 * 60);
        self.calendar.agenda_days = self.calendar.agenda_days.clamp(1, 60);
        self.tasks.default_priority = self.tasks.default_priority.min(9);
        self.tasks.purge_completed_days = self.tasks.purge_completed_days.min(3650);
        self.autoreply.repeat_days = self.autoreply.repeat_days.clamp(1, 60);
        self.spam.threshold = self.spam.threshold.clamp(50, 99);
        self.spam.min_trained = self.spam.min_trained.clamp(1, 1000);
        self.archive.older_than_days = self.archive.older_than_days.clamp(1, 3650);
        self.import.root_folder = self.import.root_folder.trim().to_string();
        if self.import.readpst.trim().is_empty() {
            self.import.readpst = ImportConfig::default().readpst;
        }
        self.send_later.undo_seconds = self.send_later.undo_seconds.min(60);
        self.send_later.morning_hour = self.send_later.morning_hour.min(23);
        self.send_later.afternoon_hour = self.send_later.afternoon_hour.min(23);
        self.send_later.max_attempts = self.send_later.max_attempts.clamp(1, 50);
        self.follow_up.default_days = self.follow_up.default_days.clamp(1, 365);
        self.follow_up.keep_done_days = self.follow_up.keep_done_days.min(3650);
        self.appearance.font_scale = self.appearance.font_scale.clamp(75, 200);
        self.appearance.font_family = self.appearance.font_family.trim().to_string();
        if self.feeds.update_minutes > 0 {
            self.feeds.update_minutes = self.feeds.update_minutes.clamp(5, 7 * 24 * 60);
        }
        self.feeds.keep_days = self.feeds.keep_days.min(3650);
        self.feeds.max_items = self.feeds.max_items.min(100_000);
        self
    }
}

/// Credenciales de cliente OAuth. Vacías: se usan las incluidas al compilar, si las hay
/// (variables `RUSTLOOK_GOOGLE_CLIENT_ID`, `RUSTLOOK_GOOGLE_CLIENT_SECRET` y
/// `RUSTLOOK_MICROSOFT_CLIENT_ID`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthConfig {
    pub google: OAuthApp,
    pub microsoft: OAuthApp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthApp {
    pub client_id: String,
    pub client_secret: String,
}

impl OAuthConfig {
    /// Client ID y secreto efectivos del proveedor (`None` si no hay client ID).
    pub fn app(&self, provider: crate::OAuthProvider) -> Option<OAuthApp> {
        use crate::OAuthProvider::*;
        let (conf, id, secret) = match provider {
            Google => (
                &self.google,
                option_env!("RUSTLOOK_GOOGLE_CLIENT_ID"),
                option_env!("RUSTLOOK_GOOGLE_CLIENT_SECRET"),
            ),
            Microsoft => (&self.microsoft, option_env!("RUSTLOOK_MICROSOFT_CLIENT_ID"), None),
        };
        if !conf.client_id.trim().is_empty() {
            return Some(conf.clone());
        }
        let id = id.filter(|s| !s.is_empty())?;
        Some(OAuthApp { client_id: id.into(), client_secret: secret.unwrap_or_default().into() })
    }
}

/// Exposición de la API REST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    pub enabled: bool,
    /// `false` (por defecto): solo 127.0.0.1. `true`: escucha en `bind`, con token obligatorio.
    pub network: bool,
    pub bind: IpAddr,
    pub port: u16,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self { enabled: true, network: false, bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED), port: 8765 }
    }
}

impl ApiConfig {
    /// Dirección efectiva: en modo local siempre 127.0.0.1, ignore lo que diga `bind`.
    pub fn listen_addr(&self) -> SocketAddr {
        let ip = if self.network { self.bind } else { IpAddr::V4(Ipv4Addr::LOCALHOST) };
        SocketAddr::new(ip, self.port)
    }

    /// En modo red la autenticación por token es obligatoria.
    pub fn requires_token(&self) -> bool {
        self.network
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_by_default() {
        let c = ApiConfig::default();
        assert_eq!(c.listen_addr(), "127.0.0.1:8765".parse().unwrap());
        assert!(!c.requires_token());
    }

    #[test]
    fn oauth_app_from_config() {
        let mut c = OAuthConfig::default();
        c.google.client_id = "gid".into();
        c.google.client_secret = "gsec".into();
        let g = c.app(crate::OAuthProvider::Google).unwrap();
        assert_eq!((g.client_id.as_str(), g.client_secret.as_str()), ("gid", "gsec"));
        if option_env!("RUSTLOOK_MICROSOFT_CLIENT_ID").is_none() {
            assert_eq!(c.app(crate::OAuthProvider::Microsoft), None);
        }
    }

    #[test]
    fn layout_in_toml() {
        let c: Config =
            serde_json::from_value(serde_json::json!({"view": {"layout": "wide"}})).unwrap();
        assert_eq!(c.view.layout, Layout::Wide);
        let d = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(d["view"]["layout"], "vertical");
    }

    #[test]
    fn old_files_and_ranges() {
        // Un config.toml de antes (solo [api]) da los valores por defecto del resto.
        let c: Config = serde_json::from_value(serde_json::json!({"api": {"port": 9000}})).unwrap();
        assert_eq!(c.api.port, 9000);
        assert_eq!(c.mail, MailConfig::default());
        let mut c = Config::default();
        c.mail.page_size = 1;
        c.calendar.agenda_days = 999;
        let c = c.clamped();
        assert_eq!((c.mail.page_size, c.calendar.agenda_days), (50, 60));
        assert_eq!(c.spam, SpamConfig::default());
        assert_eq!(c.import, ImportConfig::default());
        let mut c = Config::default();
        c.spam.threshold = 10;
        assert_eq!(c.clamped().spam.threshold, 50);
        assert_eq!(Config::default().tasks, TasksConfig::default());
        let t: TasksConfig =
            serde_json::from_value(serde_json::json!({"sort": "priority", "default_priority": 42}))
                .unwrap();
        let c = Config { tasks: t, ..Default::default() }.clamped();
        assert_eq!((c.tasks.sort, c.tasks.default_priority), (TaskSort::Priority, 9));
        let mut c = Config::default();
        c.send_later.undo_seconds = 999;
        c.send_later.morning_hour = 30;
        c.follow_up.default_days = 0;
        let c = c.clamped();
        assert_eq!(
            (c.send_later.undo_seconds, c.send_later.morning_hour, c.follow_up.default_days),
            (60, 23, 1)
        );
        let mut c = Config::default();
        c.feeds.update_minutes = 1;
        assert_eq!(c.clamped().feeds.update_minutes, 5);
        let c: Config =
            serde_json::from_value(serde_json::json!({"feeds": {"open_as": "web_page"}})).unwrap();
        assert_eq!((c.feeds.open_as, c.feeds.max_items), (FeedOpen::WebPage, 500));
    }

    #[test]
    fn appearance_in_toml() {
        let c: Config = serde_json::from_value(serde_json::json!({
            "appearance": {"theme": "dark", "density": "compact", "font_scale": 500}
        }))
        .unwrap();
        let a = c.clamped().appearance;
        assert_eq!((a.theme, a.density, a.font_scale), (Theme::Dark, Density::Compact, 200));
        assert!(a.dark_messages && a.font_family.is_empty());
        let d = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(d["appearance"]["theme"], "system");
        assert_eq!(d["appearance"]["density"], "normal");
    }

    #[test]
    fn archive_clamped() {
        let mut c = Config::default();
        c.archive.older_than_days = 0;
        assert_eq!(c.clamped().archive.older_than_days, 1);
    }

    #[test]
    fn archive_from_file() {
        let c: Config = serde_json::from_value(serde_json::json!({
            "archive": {"auto": true, "granularity": "monthly", "older_than_days": 30}
        }))
        .unwrap();
        assert!(c.archive.auto && c.archive.inbox && c.archive.keep_flagged);
        assert_eq!(c.archive.granularity, ArchiveGranularity::Monthly);
        assert_eq!(c.archive.older_than_days, 30);
        assert_eq!(Config::default().archive.granularity, ArchiveGranularity::Yearly);
    }

    #[test]
    fn network_requires_token() {
        let c = ApiConfig { network: true, ..Default::default() };
        assert_eq!(c.listen_addr(), "0.0.0.0:8765".parse().unwrap());
        assert!(c.requires_token());
    }
}

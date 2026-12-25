//! Interface language: English (the source text) or Spanish.
//!
//! Every visible English string goes through [`tr`], which returns the Spanish text when
//! Spanish is chosen and a translation exists (otherwise the English text).

use std::sync::atomic::{AtomicU8, Ordering};

/// A language the interface can be shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// English.
    English,
    /// Spanish.
    Spanish,
}

impl Language {
    /// Code used in the settings file.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }

    /// The language of a settings code (`en`, `es`, also `es_UY.UTF-8` style locales).
    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.trim().to_ascii_lowercase();
        if code.starts_with("es") {
            Some(Self::Spanish)
        } else if code.starts_with("en") {
            Some(Self::English)
        } else {
            None
        }
    }

    /// The system language when it is one of ours (from `LANG` / `LC_ALL`), else English.
    pub fn system() -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find_map(|v| Self::from_code(&v))
            .unwrap_or(Self::English)
    }
}

static LANGUAGE: AtomicU8 = AtomicU8::new(0);

/// The current interface language.
pub fn language() -> Language {
    match LANGUAGE.load(Ordering::Relaxed) {
        1 => Language::Spanish,
        _ => Language::English,
    }
}

/// Switches the interface language (takes effect on the next frame).
pub fn set_language(language: Language) {
    LANGUAGE.store(
        match language {
            Language::English => 0,
            Language::Spanish => 1,
        },
        Ordering::Relaxed,
    );
}

/// `english` in the current language.
pub fn tr(english: &'static str) -> &'static str {
    match language() {
        Language::English => english,
        Language::Spanish => spanish(english).unwrap_or(english),
    }
}

/// [`tr`] for a text with `{}` gaps, filled with `args` in order.
pub fn tr_with(english: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for (i, part) in tr(english).split("{}").enumerate() {
        if let Some(arg) = i.checked_sub(1).and_then(|i| args.get(i)) {
            let _ = write!(out, "{arg}");
        }
        out.push_str(part);
    }
    out
}

/// The Spanish text of an English string, when there is one.
#[allow(clippy::too_many_lines, clippy::match_same_arms)] // one flat table
fn spanish(english: &str) -> Option<&'static str> {
    Some(match english {
        // Workspace.
        "Channel Rack" => "Channel Rack",
        "Piano Roll" => "Piano Roll",
        "Playlist" => "Playlist",
        "Mixer" => "Mixer",
        "BROWSER" => "NAVEGADOR",
        "Samples" => "Samples",
        "Plugins" => "Plugins",
        "Bottom panel: a second view under this one" => {
            "Panel inferior: una segunda vista debajo de esta"
        }
        "Close the bottom panel" => "Cerrar el panel inferior",
        // Top bar.
        "About Nomus" => "Acerca de Nomus",
        "Play / pause" => "Reproducir / pausar",
        "Stop" => "Detener",
        "Record arm" => "Armar grabación",
        "Pattern mode: MIDI notes into the pattern. Song mode: the audio input, as a clip where playback starts." => {
            "Modo patrón: notas MIDI al patrón. Modo canción: la entrada de audio, como un clip donde empieza la reproducción."
        }
        "Metronome" => "Metrónomo",
        "Count-in: one bar of clicks before recording starts" => {
            "Cuenta atrás: un compás de clics antes de empezar a grabar"
        }
        "Tempo. Drag or type a value." => "Tempo. Arrastra o escribe un valor.",
        "Time signature" => "Compás",
        "Song position (minutes : seconds)" => "Posición (minutos : segundos)",
        "Bar : beat : step" => "Compás : tiempo : paso",
        "Settings: language, theme, sample folders, shortcuts" => {
            "Ajustes: idioma, tema, carpetas de samples, atajos"
        }
        "Minimize" => "Minimizar",
        "Maximize" => "Maximizar",
        "Restore window" => "Restaurar",
        "Close" => "Cerrar",
        "Master peak level" => "Nivel de pico del máster",
        "No audio output device found" => "No se encontró ninguna salida de audio",
        "Play the pattern or the Playlist (L)" => "Reproducir el patrón o la Playlist (L)",
        "PAT" => "PAT",
        "SONG" => "SONG",
        // Settings.
        "Settings" => "Ajustes",
        "LANGUAGE" => "IDIOMA",
        "APPEARANCE" => "APARIENCIA",
        "Theme" => "Tema",
        "Dark" => "Oscuro",
        "Light (Nomus Paper)" => "Claro (Nomus Paper)",
        "Reduce motion" => "Reducir animaciones",
        "SAMPLE FOLDERS" => "CARPETAS DE SAMPLES",
        "KEYBOARD" => "TECLADO",
        "Keyboard shortcuts…" => "Atajos de teclado…",
        // Channel Rack.
        "Pattern being edited" => "Patrón en edición",
        "New pattern" => "Nuevo patrón",
        "Velocity graph: the level of every step of the selected channel" => {
            "Gráfico de velocidad: el nivel de cada paso del canal seleccionado"
        }
        "VELOCITY" => "VELOCIDAD",
        "Drag up or down over the bars to change each step's level" => {
            "Arrastra arriba o abajo sobre las barras para cambiar el nivel de cada paso"
        }
        "drag, double-click = straight" => "arrastra, doble clic = recto",
        "STEPS" => "PASOS",
        "Pattern length in sixteenth-note steps (drag or type)" => {
            "Largo del patrón en semicorcheas (arrastra o escribe)"
        }
        "Edit" => "Editar",
        "RENAME" => "RENOMBRAR",
        "COLOUR" => "COLOR",
        "+ Add channel" => "+ Añadir canal",
        "Mute (click) / solo (Ctrl+click)" => "Silenciar (clic) / solo (Ctrl+clic)",
        "New variation of this pattern. Alt+click a pattern clip in the Playlist to cycle through its variations." => {
            "Nueva variante de este patrón. Alt+clic en un clip de patrón de la Playlist recorre sus variantes."
        }
        // Playlist.
        "Draw (P): click to place the selected pattern, drag clips to move them" => {
            "Dibujar (P): clic para colocar el patrón elegido, arrastra los clips para moverlos"
        }
        "Select (E): click a clip to select it, drag to select several" => {
            "Seleccionar (E): clic en un clip para elegirlo, arrastra para elegir varios"
        }
        "Slice (C): click where to cut, drag down to cut several tracks, Alt = cut anywhere" => {
            "Cortar (C): clic donde quieras cortar, arrastra hacia abajo para cortar varias pistas, Alt = cortar en cualquier punto"
        }
        "Mute (T): click a clip to mute or unmute it" => {
            "Silenciar (T): clic en un clip para silenciarlo o activarlo"
        }
        "Delete (D): click or drag over clips to delete them" => {
            "Borrar (D): clic o arrastra sobre los clips para borrarlos"
        }
        "Snap" => "Ajuste",
        "Snap: where clips land and how edits round" => {
            "Ajuste: dónde caen los clips y cómo se redondean las ediciones"
        }
        "Bar" => "Compás",
        "Beat" => "Tiempo",
        "Step" => "Paso",
        "None" => "Ninguno",
        "Follow the playhead: the view scrolls with playback" => {
            "Seguir el cabezal: la vista avanza con la reproducción"
        }
        "Zoom (Ctrl + mouse wheel)" => "Zoom (Ctrl + rueda del ratón)",
        "Mouse and keyboard" => "Ratón y teclado",
        "Track" => "Pista",
        "Mute track" => "Silenciar pista",
        "Solo track (only soloed tracks are heard)" => "Solo (solo se oyen las pistas en solo)",
        "Click: record onto this track · right-click: name, colour, mixer insert" => {
            "Clic: grabar en esta pista · clic derecho: nombre, color, insert del mixer"
        }
        "Gain" => "Ganancia",
        "Fade in" => "Fundido de entrada",
        "Fade out" => "Fundido de salida",
        "Muted" => "Silenciado",
        "Clip gain in dB (drag, double-click = 0 dB)" => {
            "Ganancia del clip en dB (arrastra, doble clic = 0 dB)"
        }
        "Fade-in length (drag, or drag the clip's top-left corner)" => {
            "Largo del fundido de entrada (arrastra, o arrastra la esquina superior izquierda del clip)"
        }
        "Fade-out length (drag, or drag the clip's top-right corner)" => {
            "Largo del fundido de salida (arrastra, o arrastra la esquina superior derecha del clip)"
        }
        "Mute the selected clips (Alt+M)" => "Silenciar los clips elegidos (Alt+M)",
        "Duplicate the selected clips after themselves (Ctrl+B)" => {
            "Duplicar los clips elegidos a continuación (Ctrl+B)"
        }
        "Delete the selected clips (Delete)" => "Borrar los clips elegidos (Supr)",
        "Cut the selected clips at the song position (Ctrl+K)" => {
            "Cortar los clips elegidos en la posición de la canción (Ctrl+K)"
        }
        "clips selected" => "clips elegidos",
        "Recording" => "Grabando",
        "from" => "desde",
        "onto" => "en",
        "first free track" => "la primera pista libre",
        "Count-in" => "Cuenta atrás",
        "Input level" => "Nivel de entrada",
        // Mixer.
        "RECORD INPUT" => "ENTRADA DE GRABACIÓN",
        "Refresh" => "Actualizar",
        "List input devices again (after plugging one in)" => {
            "Volver a listar las entradas (después de conectar una)"
        }
        "Not connected: the default input will be used" => {
            "No conectada: se usará la entrada predeterminada"
        }
        "System default input" => "Entrada predeterminada del sistema",
        "Ins" => "Ins",
        "Pan" => "Paneo",
        "Volume" => "Volumen",
        "No colour" => "Sin color",
        "Rename" => "Renombrar",
        "Track colour" => "Color de la pista",
        "Route to" => "Enviar a",
        "Add to" => "Añadir a",
        "Audio goes to" => "El audio va a",
        "EFFECTS" => "EFECTOS",
        "INSTRUMENTS" => "INSTRUMENTOS",
        "PLUGINS" => "PLUGINS",
        "INPUTS" => "ENTRADAS",
        "SENDS" => "ENVÍOS",
        "LIMITER" => "LIMITADOR",
        "CHANNELS" => "CANALES",
        "PLAYLIST TRACKS (AUDIO)" => "PISTAS DE LA PLAYLIST (AUDIO)",
        "+ Add" => "+ Añadir",
        "+ Send" => "+ Envío",
        "Slot" => "Ranura",
        "Mix" => "Mezcla",
        "Open" => "Abrir",
        "Move up" => "Subir",
        "Move down" => "Bajar",
        "Replace with" => "Reemplazar por",
        "Rescan" => "Buscar de nuevo",
        "Automate a parameter…" => "Automatizar un parámetro…",
        "+ Add effect or plugin" => "+ Añadir efecto o plugin",
        "Add an effect or plugin here" => "Añadir un efecto o plugin aquí",
        "Search effects and plugins" => "Buscar efectos y plugins",
        "all effect slots are in use" => "todas las ranuras de efectos están ocupadas",
        "Effects on or off for this track" => {
            "Activar o desactivar todos los efectos de esta pista"
        }
        "Switch the effect on or off (it stays in the chain)" => {
            "Activar o desactivar el efecto (sigue en la cadena)"
        }
        "Click: open · drag: change the order · right-click: more" => {
            "Clic: abrir · arrastrar: cambiar el orden · clic derecho: más"
        }
        "Send it to the master instead" => "Enviarlo directo al máster",
        "Choose what plays through this insert" => "Elegir qué suena por este insert",
        "The master never gets louder than this" => "El máster nunca suena más fuerte que esto",
        "Plugins unavailable." => "Plugins no disponibles.",
        "No CLAP or VST3 plugins found." => "No se encontraron plugins CLAP ni VST3.",
        "Looks for CLAP and VST3 plugins in the standard folders" => {
            "Busca plugins CLAP y VST3 en las carpetas estándar"
        }
        // File menu.
        "File" => "Archivo",
        "New" => "Nuevo",
        "Open…" => "Abrir…",
        "Save" => "Guardar",
        "Save as…" => "Guardar como…",
        "Export…" => "Exportar…",
        "Undo" => "Deshacer",
        "Redo" => "Rehacer",
        "Check for updates" => "Buscar actualizaciones",
        "Export audio…" => "Exportar audio…",
        "Off" => "No",
        "1/4 step" => "1/4 paso",
        "1/2 step" => "1/2 paso",
        "Quantize" => "Cuantizar",
        "Snap the starts of all notes to the grid (Q)" => {
            "Ajustar el inicio de todas las notas a la cuadrícula (Q)"
        }
        "Snap the starts of the selected notes to the grid (Q)" => {
            "Ajustar el inicio de las notas elegidas a la cuadrícula (Q)"
        }
        "Add a channel to write notes." => "Añade un canal para escribir notas.",
        "Export pattern as MIDI…" => "Exportar patrón como MIDI…",
        "Import MIDI…" => "Importar MIDI…",
        "Nomus didn't close cleanly. Restore the autosaved project?" => {
            "Nomus no se cerró bien. ¿Recuperar el proyecto autoguardado?"
        }
        "Restore" => "Recuperar",
        "Discard" => "Descartar",
        // Leaving with unsaved changes.
        "Save the changes?" => "¿Guardar los cambios?",
        "If you don't save them, the changes are lost." => {
            "Si no los guardas, los cambios se pierden."
        }
        "Don't save" => "No guardar",
        "Cancel" => "Cancelar",
        // Browser.
        "Remove" => "Quitar",
        "Add folder…" => "Añadir carpeta…",
        "Choose the folder to browse" => "Elegir la carpeta a explorar",
        "Remove from list" => "Quitar de la lista",
        "Choose folder…" => "Elegir carpeta…",
        "Click a file to listen. Drag it onto a track to use it." => {
            "Clic en un archivo para escucharlo. Arrástralo a una pista para usarlo."
        }
        "Click to listen" => "Clic para escuchar",
        "Samples unavailable." => "Samples no disponibles.",
        "No sample folder." => "Sin carpeta de samples.",
        "Up one folder" => "Subir una carpeta",
        "Stop the preview (Esc, or click the file again)" => {
            "Detener la escucha (Esc, o clic de nuevo en el archivo)"
        }
        "No audio files here." => "No hay archivos de audio aquí.",
        "Add to Playlist at the start marker" => "Añadir a la Playlist en el marcador",
        "Add to Channel Rack" => "Añadir al Channel Rack",
        // Instruments and mixer.
        "Sampler (selected file)" => "Sampler (archivo elegido)",
        "Select a sample in the browser first" => "Elige primero un sample en el navegador",
        "Nomus closed while recording, but the take was saved. Add it to this project?" => {
            "Nomus se cerró mientras grababa, pero la toma se guardó. ¿Agregarla a este proyecto?"
        }
        "Add take" => "Agregar toma",
        "Not now" => "Ahora no",
        "File missing or unreadable" => "Archivo inexistente o ilegible",
        "Use file selected in browser" => "Usar el archivo elegido en el navegador",
        "Mute" => "Silenciar",
        "Solo" => "Solo",
        "Scan for plugins" => "Buscar plugins",
        "No effect plugins found." => "No se encontraron plugins de efectos.",
        "Remove send" => "Quitar envío",
        "Send this insert to a bus (a higher-numbered insert)" => {
            "Enviar este canal a un bus (un canal de número mayor)"
        }
        "Microphone or line input used when recording audio" => {
            "Micrófono o entrada de línea usada al grabar audio"
        }
        "Tools: P draw · E select · C slice · T mute · D delete\n\
Left click: place the selected pattern · drag a clip to move it, its edges to resize\n\
Audio clips: drag the small squares on the top corners to fade in and out\n\
Right click: delete a clip · right-drag: delete every clip you pass over\n\
Delete: delete the selection · Ctrl+D: duplicate it · Alt+M: mute it\n\
Ctrl + mouse wheel: zoom at the cursor · Page Up / Page Down: zoom\n\
Middle button drag: move the view · wheel: scroll tracks · Shift + wheel: scroll time\n\
Ruler: click or drag to set where playback and recording start · Ctrl + drag: loop region\n\
Slice: cuts on the finest lines you see, so zoom in to cut smaller · drag down: cut several tracks\n\
Alt: ignore the snap while placing, moving or cutting\n\
Home: back to the start · Shift+0: centre on the song position · Shift+4: show the whole song" => {
            "Herramientas: P dibujar · E seleccionar · C cortar · T silenciar · D borrar\n\
Clic izquierdo: coloca el patrón elegido · arrastra un clip para moverlo, sus bordes para cambiar el largo\n\
Clips de audio: arrastra los cuadraditos de las esquinas superiores para los fundidos\n\
Clic derecho: borra un clip · arrastrar con clic derecho: borra cada clip que tocas\n\
Supr: borra la selección · Ctrl+D: la duplica · Alt+M: la silencia\n\
Ctrl + rueda: zoom en el cursor · Re Pág / Av Pág: zoom\n\
Arrastrar con botón central: mueve la vista · rueda: pistas · Shift + rueda: tiempo\n\
Regla: clic o arrastra para elegir dónde empieza la reproducción y la grabación · Ctrl + arrastrar: bucle\n\
Cortar: corta en las líneas más finas que ves, acerca el zoom para cortar más pequeño · arrastrar hacia abajo: corta varias pistas\n\
Alt: ignora el ajuste al colocar, mover o cortar\n\
Inicio: vuelve al principio · Shift+0: centra en la posición · Shift+4: muestra toda la canción"
        }
        // Messages, menus and windows.
        "Open in Piano Roll" => "Abrir en el Piano Roll",
        "Delete channel" => "Borrar canal",
        "Automate" => "Automatizar",
        "Click to add a point · drag to move · right-click to delete" => {
            "Clic para agregar un punto · arrastrar para moverlo · clic derecho para borrarlo"
        }
        "Automation clip for {} added to the Playlist" => {
            "Se agregó a la Playlist un clip de automatización para {}"
        }
        "Export audio" => "Exportar audio",
        "Renders the song (or its loop region), then a 2 s release tail." => {
            "Exporta la canción (o la zona de bucle) y 2 s más para que termine de sonar."
        }
        "Renders the current pattern, then a 2 s release tail." => {
            "Exporta el patrón actual y 2 s más para que termine de sonar."
        }
        "Format" => "Formato",
        "Loops" => "Repeticiones",
        "Stems" => "Pistas separadas",
        "One file per mixer track" => "Un archivo por canal del mixer",
        "Writes a file for every mixer track that has channels routed to it, into a folder you choose." => {
            "Guarda un archivo por cada canal del mixer que tiene sonidos, en la carpeta que elijas."
        }
        "Octave" => "Octava",
        "Press keys…" => "Pulsa las teclas…",
        "Keyboard shortcuts" => "Atajos de teclado",
        "Click a shortcut, then press the new keys. Esc cancels, Backspace removes it." => {
            "Haz clic en un atajo y pulsa las teclas nuevas. Esc cancela, Retroceso lo quita."
        }
        "Reset to defaults" => "Volver a los originales",
        "Type a command…" => "Escribe un comando…",
        "No matching command" => "Ningún comando coincide",
        "Play / Stop" => "Reproducir / Detener",
        "Metronome on/off" => "Metrónomo sí/no",
        "Pattern mode" => "Modo patrón",
        "Song mode" => "Modo canción",
        "Show Channel Rack" => "Mostrar Channel Rack",
        "Show Piano Roll" => "Mostrar Piano Roll",
        "Show Playlist" => "Mostrar Playlist",
        "Show Mixer" => "Mostrar Mixer",
        "Show/hide browser" => "Mostrar/ocultar navegador",
        "New project" => "Proyecto nuevo",
        "Open project…" => "Abrir proyecto…",
        "Save project" => "Guardar proyecto",
        "Save project as…" => "Guardar proyecto como…",
        "New pattern variation" => "Nueva variación del patrón",
        "Toggle light/dark theme" => "Cambiar tema claro/oscuro",
        "Reduce motion on/off" => "Reducir movimiento sí/no",
        "Clone pattern" => "Clonar patrón",
        "Delete pattern" => "Borrar patrón",
        "A project keeps at least one pattern" => "El proyecto necesita al menos un patrón",
        "Could not start plugin {}: {}" => "No se pudo iniciar el plugin {}: {}",
        "Could not open the plugin editor: {}" => "No se pudo abrir la ventana del plugin: {}",
        "Could not restart a plugin: {}" => "No se pudo reiniciar un plugin: {}",
        "Plugin not running." => "El plugin no está funcionando.",
        "This plugin's editor cannot be shown in its own window yet." => {
            "La ventana de este plugin todavía no se puede mostrar."
        }
        "Close editor" => "Cerrar ventana",
        "Open editor" => "Abrir ventana",
        "Could not import {}: {}" => "No se pudo importar {}: {}",
        "{} has no notes" => "{} no tiene notas",
        " (file tempo {} BPM)" => " (tempo del archivo: {} BPM)",
        "Imported {}: {} channel(s) in a new pattern{}" => {
            "Se importó {}: {} canal(es) en un patrón nuevo{}"
        }
        "Could not load sample: {}" => "No se pudo cargar el audio: {}",
        "Only audio files (wav, mp3, flac, ogg, aiff) can be dropped here" => {
            "Aquí solo se pueden soltar archivos de audio (wav, mp3, flac, ogg, aiff)"
        }
        "Opened {}" => "Se abrió {}",
        "Could not open: {}" => "No se pudo abrir: {}",
        "Saved {}" => "Se guardó {}",
        "Could not save: {}" => "No se pudo guardar: {}",
        "Could not read {}: {}" => "No se pudo leer {}: {}",
        "Exported {}" => "Se exportó {}",
        "Could not export MIDI: {}" => "No se pudo exportar el MIDI: {}",
        "Recording failed: {}" => "No se pudo grabar: {}",
        "Export failed: {}" => "No se pudo exportar: {}",
        "MIDI input: {}" => "Entrada MIDI: {}",
        "No sound: the audio output was disconnected ({})" => {
            "Sin sonido: se desconectó la salida de audio ({})"
        }
        "Exported {} stems to {}" => "Se exportaron {} pistas en {}",
        "Recorded {} s to {}" => "Se grabaron {} s en {}",
        "Exported {} s to {}" => "Se exportaron {} s en {}",
        "No folder for recordings" => "No hay carpeta para las grabaciones",
        "Stopped before recording started: nothing saved" => {
            "Se detuvo antes de empezar a grabar: no se guardó nada"
        }
        "The audio output changed: playing on the new one" => {
            "Cambió la salida de audio: el sonido sigue por la nueva"
        }
        " (some audio was dropped: the disk was too slow)" => {
            " (se perdió algo de audio: el disco es muy lento)"
        }
        "The recording input was disconnected: the take ends there" => {
            "Se desconectó la entrada de grabación: la toma termina ahí"
        }
        "Checking for updates" => "Buscando actualizaciones",
        "Nomus is up to date" => "Nomus está actualizado",
        "Update installed" => "Actualización instalada",
        "Could not update Nomus" => "No se pudo actualizar Nomus",
        "A new version of Nomus is available" => "Hay una versión nueva de Nomus",
        "Asking GitHub for the latest release…" => "Consultando la última versión en GitHub…",
        "Hide" => "Ocultar",
        "Later" => "Más tarde",
        "Open download page" => "Abrir la página de descarga",
        "Skip this version" => "Omitir esta versión",
        "You can keep working while it downloads." => {
            "Puedes seguir trabajando mientras se descarga."
        }
        "Restart now" => "Reiniciar ahora",
        "Update now" => "Actualizar ahora",
        "Version {} is the latest release." => "La versión {} es la última.",
        "Updating to Nomus {}" => "Actualizando a Nomus {}",
        "Nomus {} is ready. Restart Nomus to start using it." => {
            "Nomus {} está listo. Reinicia Nomus para empezar a usarlo."
        }
        "Nomus {} is out. You have {}." => "Ya salió Nomus {}. Tienes la {}.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish_falls_back_to_english() {
        set_language(Language::Spanish);
        assert_eq!(tr("Settings"), "Ajustes");
        assert_eq!(tr("No such text"), "No such text");
        assert_eq!(
            tr_with("Could not save: {}", &[&7]),
            "No se pudo guardar: 7"
        );
        set_language(Language::English);
        assert_eq!(tr("Settings"), "Settings");
    }

    #[test]
    fn codes_round_trip() {
        assert_eq!(Language::from_code("es_UY.UTF-8"), Some(Language::Spanish));
        assert_eq!(Language::from_code("en"), Some(Language::English));
        assert_eq!(Language::from_code("fr"), None);
    }
}

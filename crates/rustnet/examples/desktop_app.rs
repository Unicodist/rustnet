//! A desktop application: notes in a window. The page (`desktop_app/`) calls
//! Rust, and Rust tells every window when the notes change.
//!
//! ```sh
//! cargo run -p rustnet --example desktop_app --features desktop
//! ```

use rustnet::prelude::*;
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[derive(Clone, Serialize)]
struct Note {
    id: Guid,
    text: String,
}

/// A singleton service. Handlers and other services share it.
#[derive(Default)]
struct NoteStore {
    notes: Mutex<Vec<Note>>,
}

impl NoteStore {
    fn all(&self) -> Vec<Note> {
        self.notes.lock().unwrap().clone()
    }

    fn add(&self, text: String) -> Result<()> {
        let text = text.trim();
        if text.is_empty() || text.len() > 1000 {
            return Err(Exception::argument("text", "A note has between 1 and 1000 characters."));
        }
        self.notes.lock().unwrap().push(Note { id: Guid::new_guid(), text: text.to_owned() });
        Ok(())
    }

    fn remove(&self, id: Guid) {
        self.notes.lock().unwrap().retain(|note| note.id != id);
    }
}

fn main() -> Result<()> {
    let mut builder = DesktopApplication::create_builder_with_args(std::env::args().skip(1));
    builder.services.add_singleton_instance(Arc::new(NoteStore::default()));
    builder.use_content(embedded_content!("examples/desktop_app": "index.html", "app.js", "styles.css"));
    let app = builder.build()?;

    app.handle("notes", |event, ()| async move { Ok(event.get_required_service::<NoteStore>()?.all()) })?;
    app.handle("add-note", |event, text: String| async move {
        event.get_required_service::<NoteStore>()?.add(text)?;
        notes_changed(&event)
    })?;
    app.handle("remove-note", |event, id: Guid| async move {
        event.get_required_service::<NoteStore>()?.remove(id);
        notes_changed(&event)
    })?;
    app.handle("new-window", |event, ()| async move {
        event.get_required_service::<dyn IWindowManager>()?.create_window(window_options())?;
        Ok(())
    })?;

    app.create_window(window_options())?;
    app.run()
}

fn notes_changed(event: &IpcInvokeEvent) -> Result<()> {
    let notes = event.get_required_service::<NoteStore>()?.all();
    event.get_required_service::<dyn IWindowManager>()?.broadcast("notes-changed", &notes)
}

fn window_options() -> BrowserWindowOptions {
    BrowserWindowOptions {
        title: "Notes".into(),
        width: 480.0,
        height: 560.0,
        min_size: Some((320.0, 240.0)),
        ..Default::default()
    }
}

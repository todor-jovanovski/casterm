//! Requests about a project's board, notes and canvas, which are files.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use casterm_paper::board::Board;
use casterm_paper::canvas::{self, Scene};
use casterm_paper::{Folder, notes};
use casterm_proto::{Request, paths};
use serde_json::{Value, json};

use crate::core::Core;

impl Core {
    pub(crate) fn about_paper(&self, request: Request) -> Result<Value> {
        let folder = |cwd: Option<PathBuf>| Folder::of(&self.folder(cwd, None));
        match request {
            Request::Board { path, cwd } => {
                let path = path.unwrap_or_else(|| folder(cwd).board());
                Ok(json!({ "path": path, "columns": Board::load(&path)?.columns }))
            }
            Request::AddCard { text, column, path, cwd } => {
                change_board(path.unwrap_or_else(|| folder(cwd).board()), |board| board.add(&text, column.as_deref()))
            }
            Request::MoveCard { card, column, path, cwd } => {
                change_board(path.unwrap_or_else(|| folder(cwd).board()), |board| board.move_named(&card, &column))
            }
            Request::Note { name, text, cwd } => {
                Ok(json!({ "path": notes::append(&folder(cwd).notes(), &name, &text)? }))
            }
            Request::Canvas { path, cwd } => {
                let path = path.unwrap_or_else(|| folder(cwd).canvas());
                let scene = Scene::load(&path)?;
                Ok(json!({ "path": path, "elements": scene.visible().collect::<Vec<_>>() }))
            }
            Request::Draw { elements, erase, path, cwd } => {
                let path = path.unwrap_or_else(|| folder(cwd).canvas());
                let mut scene = Scene::load(&path)?;
                scene.erase(&erase);
                let nothing = elements.as_array().is_some_and(Vec::is_empty) && !erase.is_empty();
                let ids = if nothing { Vec::new() } else { scene.draw(elements)? };
                scene.save(&path)?;
                Ok(json!({ "path": path, "drawn": ids }))
            }
            Request::CanvasImage { path, cwd } => {
                let path = path.unwrap_or_else(|| folder(cwd).canvas());
                let image = canvas::png(&Scene::load(&path)?)?;
                let file =
                    paths::home().join("canvas-images").join(path.with_extension("png").file_name().context("a file")?);
                crate::persist::write_atomically(&file, &image)?;
                Ok(json!({ "image": file }))
            }
            other => bail!("this is no request of a client's: {other:?}"),
        }
    }
}

fn change_board(path: PathBuf, change: impl FnOnce(&mut Board) -> Result<()>) -> Result<Value> {
    let mut board = Board::load(&path)?;
    change(&mut board)?;
    board.save(&path)?;
    Ok(json!({ "path": path }))
}

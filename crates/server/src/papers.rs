//! Requests about a project's board, notes and canvas, which are files.

use std::path::PathBuf;

use anyhow::{Context, Result};
use casterm_paper::board::Board;
use casterm_paper::canvas::{self, Scene};
use casterm_paper::{Folder, notes};
use casterm_proto::paths;
use casterm_proto::request::Paper;
use serde_json::{Value, json};

use crate::core::Core;

impl Core {
    fn papers(&self, cwd: Option<PathBuf>) -> Folder {
        Folder::of(&self.folder(cwd, None))
    }

    fn canvas_file(&self, paper: Paper) -> PathBuf {
        paper.path.unwrap_or_else(|| self.papers(paper.cwd).canvas())
    }

    fn board_file(&self, paper: Paper) -> PathBuf {
        paper.path.unwrap_or_else(|| self.papers(paper.cwd).board())
    }

    pub(crate) fn board(&self, paper: Paper) -> Result<Value> {
        let path = self.board_file(paper);
        let board = Board::load(&path)?;
        let text = format!("{}\n\nIts file is {}", board.outline(), path.display());
        Ok(json!({ "text": text, "path": path, "columns": board.columns }))
    }

    pub(crate) fn change_board(&self, paper: Paper, change: impl FnOnce(&mut Board) -> Result<()>) -> Result<Value> {
        let path = self.board_file(paper);
        let mut board = Board::load(&path)?;
        change(&mut board)?;
        board.save(&path)?;
        Ok(json!({ "path": path }))
    }

    pub(crate) fn note(&self, name: &str, text: &str, cwd: Option<PathBuf>) -> Result<Value> {
        Ok(json!({ "path": notes::append(&self.papers(cwd).notes(), name, text)? }))
    }

    pub(crate) fn canvas(&self, paper: Paper) -> Result<Value> {
        let path = self.canvas_file(paper);
        let scene = Scene::load(&path)?;
        let outline = Some(scene.outline()).filter(|it| !it.is_empty()).unwrap_or_else(|| "Nothing is on it".into());
        let text = format!("{outline}\n\nIts file is {}", path.display());
        Ok(json!({ "text": text, "path": path, "elements": scene.visible().collect::<Vec<_>>() }))
    }

    pub(crate) fn draw(&self, elements: Value, erase: &[String], paper: Paper) -> Result<Value> {
        let path = self.canvas_file(paper);
        let mut scene = Scene::load(&path)?;
        scene.erase(erase);
        let only_erases = elements.as_array().is_some_and(Vec::is_empty) && !erase.is_empty();
        let ids = if only_erases { Vec::new() } else { scene.draw(elements)? };
        scene.save(&path)?;
        let drawn = if ids.is_empty() { "Erased".into() } else { format!("Drew {}", ids.join(", ")) };
        Ok(json!({ "text": drawn, "path": path, "drawn": ids }))
    }

    pub(crate) fn canvas_image(&self, paper: Paper) -> Result<Value> {
        let path = self.canvas_file(paper);
        let image = canvas::png(&Scene::load(&path)?)?;
        let name = path.with_extension("png");
        let file = paths::home().join("canvas-images").join(name.file_name().context("a file")?);
        paths::write(&file, image)?;
        Ok(json!({ "text": file, "image": file }))
    }
}

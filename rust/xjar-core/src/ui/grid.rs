// SPDX-License-Identifier: GPL-3.0-only
//! Rust port of XNOW Play's `library_grid.hpp`: 7-column, 2-visible-row game grid with
//! optional 2-column-wide featured first tile.

use egui::{Rect, pos2, vec2};

use super::style::{CONTENT_W, CONTENT_X, GAP};

pub const COLUMNS: usize = 7;
pub const VISIBLE_ROWS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub row: usize,
    pub col: usize,
    pub col_span: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct GridMetrics {
    pub tile_w: f32,
    pub cover_h: f32,
    #[allow(dead_code)]
    pub caption_h: f32,
    pub tile_h: f32,
    pub gap_x: f32,
    pub row_pitch: f32,
}

pub fn catalog_metrics() -> GridMetrics {
    let tile_w = (CONTENT_W - ((COLUMNS - 1) as f32) * GAP) / (COLUMNS as f32);
    let cover_h = tile_w * 888.0 / 628.0;
    let caption_h = 66.0;
    let tile_h = cover_h + caption_h;
    GridMetrics {
        tile_w,
        cover_h,
        caption_h,
        tile_h,
        gap_x: GAP,
        row_pitch: tile_h + 16.0,
    }
}

pub fn search_metrics() -> GridMetrics {
    let cover_h = 282.0;
    let tile_w = cover_h * 628.0 / 888.0;
    let caption_h = 64.0;
    let tile_h = cover_h + caption_h;
    let gap_x = (CONTENT_W - (COLUMNS as f32) * tile_w) / ((COLUMNS - 1) as f32);
    GridMetrics {
        tile_w,
        cover_h,
        caption_h,
        tile_h,
        gap_x,
        row_pitch: tile_h + 12.0,
    }
}

pub fn metrics(compact: bool) -> GridMetrics {
    if compact {
        search_metrics()
    } else {
        catalog_metrics()
    }
}

pub fn cell_of(index: usize, featured: bool) -> Cell {
    if !featured {
        return Cell {
            row: index / COLUMNS,
            col: index % COLUMNS,
            col_span: 1,
        };
    }
    if index == 0 {
        return Cell {
            row: 0,
            col: 0,
            col_span: 2,
        };
    }
    if index < COLUMNS - 1 {
        return Cell {
            row: 0,
            col: index + 1,
            col_span: 1,
        };
    }
    let rem = index - (COLUMNS - 1);
    Cell {
        row: 1 + rem / COLUMNS,
        col: rem % COLUMNS,
        col_span: 1,
    }
}

pub fn row_start(row: usize, featured: bool) -> usize {
    if !featured || row == 0 {
        row * COLUMNS
    } else {
        (COLUMNS - 1) + (row - 1) * COLUMNS
    }
}

pub fn row_length(row: usize, count: usize, featured: bool) -> usize {
    let start = row_start(row, featured);
    if start >= count {
        return 0;
    }
    let max_in_row = if featured && row == 0 {
        COLUMNS - 1
    } else {
        COLUMNS
    };
    max_in_row.min(count - start)
}

pub fn total_rows(count: usize, featured: bool) -> usize {
    if count == 0 {
        return 0;
    }
    cell_of(count - 1, featured).row + 1
}

pub fn first_row(selected: usize, featured: bool) -> usize {
    let row = cell_of(selected, featured).row;
    if row < VISIBLE_ROWS {
        0
    } else {
        row + 1 - VISIBLE_ROWS
    }
}

pub fn index_at(row: usize, col: usize, count: usize, featured: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let start = row_start(row, featured);
    let len = row_length(row, count, featured);
    if len == 0 {
        return count - 1;
    }
    if featured && row == 0 {
        if col <= 1 {
            return 0;
        }
        return (col - 1).min(len - 1);
    }
    start + col.min(len - 1)
}

pub fn move_selection(selected: usize, count: usize, dx: i32, dy: i32, featured: bool) -> usize {
    if count == 0 || selected >= count {
        return 0;
    }
    let cell = cell_of(selected, featured);
    if dy < 0 && cell.row > 0 {
        return index_at(cell.row - 1, cell.col, count, featured);
    }
    if dy > 0 && cell.row + 1 < total_rows(count, featured) {
        return index_at(cell.row + 1, cell.col, count, featured);
    }
    let start = row_start(cell.row, featured);
    let len = row_length(cell.row, count, featured);
    if dx < 0 && selected > start {
        return selected - 1;
    }
    if dx > 0 && selected + 1 < start + len {
        return selected + 1;
    }
    selected
}

pub fn tile_rect(index: usize, featured: bool, y: f32, compact: bool) -> Rect {
    let m = metrics(compact);
    let c = cell_of(index, featured);
    let x = CONTENT_X + (c.col as f32) * (m.tile_w + m.gap_x);
    let ty = y + (c.row as f32) * m.row_pitch;
    let w = (c.col_span as f32) * m.tile_w + ((c.col_span - 1) as f32) * m.gap_x;
    Rect::from_min_size(pos2(x, ty), vec2(w, m.tile_h))
}

pub fn art_rect(tile: Rect, compact: bool) -> Rect {
    let m = metrics(compact);
    let h = if tile.width() > m.tile_w + 1.0 {
        tile.width() * 9.0 / 16.0
    } else {
        m.cover_h
    };
    Rect::from_min_size(tile.min, vec2(tile.width(), h))
}

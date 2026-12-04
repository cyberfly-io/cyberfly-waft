use anyhow::{Result, anyhow};
use qrcode::{Color, QrCode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn encode(data: &str) -> Result<Self> {
        let code =
            QrCode::new(data.as_bytes()).map_err(|e| anyhow!("QR code generation failed: {e}"))?;
        let size = code.width();
        let modules = code
            .to_colors()
            .into_iter()
            .map(|c| c == Color::Dark)
            .collect();
        Ok(Self { size, modules })
    }

    pub fn is_dark(&self, row: usize, col: usize) -> bool {
        self.modules
            .get(row * self.size + col)
            .copied()
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_square_qr_matrix() {
        let qr = QrMatrix::encode("k:0123456789abcdef").unwrap();
        assert!(qr.size >= 21);
        assert_eq!(qr.modules.len(), qr.size * qr.size);
        // Top-left finder pattern corner is always dark.
        assert!(qr.is_dark(0, 0));
    }
}

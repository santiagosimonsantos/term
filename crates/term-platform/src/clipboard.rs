pub struct Clipboard {
    inner: arboard::Clipboard,
}

impl Clipboard {
    pub fn new() -> Result<Self, String> {
        let inner = arboard::Clipboard::new().map_err(|e| format!("clipboard init: {e}"))?;
        Ok(Self { inner })
    }

    pub fn get_text(&mut self) -> Result<String, String> {
        self.inner
            .get_text()
            .map_err(|e| format!("clipboard read: {e}"))
    }

    pub fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.inner
            .set_text(text)
            .map_err(|e| format!("clipboard write: {e}"))
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Text saved to be used in many messages: signatures, blocks and templates.
//!
//! The formatting of all of them is what the composer can write; anything else in the HTML that
//! arrives through the API is left out when saving it.

use crate::rich::RichText;
use crate::{AttachmentData, Error, Result};
use rustlook_i18n::{tr, trf};
use serde::{Deserialize, Serialize};

/// One of the signatures of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub name: String,
    /// Plain text version.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub html: Option<String>,
    /// Images that the HTML shows, by their Content-ID.
    #[serde(default)]
    pub images: Vec<AttachmentData>,
    /// The one that new messages get. An account can have none.
    #[serde(default)]
    pub default: bool,
}

/// Piece of text that can be inserted in any message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextBlock {
    pub id: i64,
    #[serde(flatten)]
    pub content: NewTextBlock,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTextBlock {
    pub name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub images: Vec<AttachmentData>,
}

/// Reusable message template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    pub id: i64,
    #[serde(flatten)]
    pub content: NewTemplate,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTemplate {
    pub name: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub images: Vec<AttachmentData>,
}

/// Cleans the HTML, writes the plain text if it is missing and drops the images not shown.
fn tidy(body: &mut String, html: &mut Option<String>, images: &mut Vec<AttachmentData>) {
    *html = html.take().filter(|h| !h.trim().is_empty()).map(|h| {
        let rich = RichText::from_html(&h);
        if body.trim().is_empty() {
            *body = rich.to_plain();
        }
        rich.to_html()
    });
    let shown = html.as_deref().unwrap_or_default();
    images.retain(|i| {
        i.content_id.as_deref().is_some_and(|c| shown.contains(&format!("\"cid:{c}\"")))
    });
    body.truncate(body.trim_end().len());
}

impl NewTextBlock {
    pub fn checked(mut self) -> Result<Self> {
        self.name = self.name.trim().into();
        if self.name.is_empty() {
            return Err(Error::Invalid(tr("the block needs a name").into()));
        }
        tidy(&mut self.body, &mut self.html, &mut self.images);
        if self.body.is_empty() && self.html.is_none() {
            return Err(Error::Invalid(tr("the block is empty").into()));
        }
        Ok(self)
    }
}

impl NewTemplate {
    pub fn checked(mut self) -> Result<Self> {
        self.name = self.name.trim().into();
        if self.name.is_empty() {
            return Err(Error::Invalid(tr("the template needs a name").into()));
        }
        tidy(&mut self.body, &mut self.html, &mut self.images);
        Ok(self)
    }
}

/// Checks the signatures of an account: each one with a name of its own and some text, and at
/// most one by default.
pub fn check_signatures(signatures: &[Signature]) -> Result<Vec<Signature>> {
    let mut out: Vec<Signature> = Vec::new();
    for s in signatures {
        let mut s = s.clone();
        s.name = s.name.trim().into();
        if s.name.is_empty() {
            return Err(Error::Invalid(tr("the signature needs a name").into()));
        }
        tidy(&mut s.body, &mut s.html, &mut s.images);
        if s.body.is_empty() && s.html.is_none() {
            return Err(Error::Invalid(trf!("the signature “{}” is empty", s.name)));
        }
        if out.iter().any(|o| o.name.to_lowercase() == s.name.to_lowercase()) {
            return Err(Error::Invalid(trf!("there are two signatures called “{}”", s.name)));
        }
        if s.default && out.iter().any(|o| o.default) {
            return Err(Error::Invalid(tr("only one signature can be the default").into()));
        }
        out.push(s);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature(name: &str, body: &str) -> Signature {
        Signature { name: name.into(), body: body.into(), ..Default::default() }
    }

    #[test]
    fn signatures_are_checked() {
        let image = |id: &str| AttachmentData {
            filename: None,
            content_type: "image/png".into(),
            content_id: Some(id.into()),
            data: vec![1],
        };
        let html = "<p><b>Ana</b><script>x</script> <img src=\"cid:logo\"></p>";
        let rich = Signature {
            html: Some(html.into()),
            images: vec![image("logo"), image("other")],
            default: true,
            ..signature(" Trabajo ", "")
        };
        let out = check_signatures(&[rich, signature("Personal", "Ana\n\n")]).unwrap();
        assert_eq!((out[0].name.as_str(), out[1].body.as_str()), ("Trabajo", "Ana"));
        assert!(out[0].body.starts_with("Ana ["), "{}", out[0].body);
        assert!(!out[0].html.as_ref().unwrap().contains("script"));
        assert_eq!(out[0].images, [image("logo")]);

        let default = |s| Signature { default: true, ..s };
        for bad in [
            vec![signature(" ", "Ana")],
            vec![signature("a", " \n")],
            vec![signature("a", "x"), signature("A", "y")],
            vec![default(signature("a", "x")), default(signature("b", "y"))],
        ] {
            assert!(check_signatures(&bad).is_err(), "{bad:?}");
        }
    }
}

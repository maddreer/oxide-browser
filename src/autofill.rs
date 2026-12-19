//! Saved addresses and payment cards for filling in forms.
//! Card numbers are encrypted with Windows DPAPI, like saved passwords, so only this Windows account can read
//! them. Security codes (CVV) are never stored, the same as in Chrome and Edge.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Address {
    pub id: String,
    pub name: String,
    pub org: String,
    pub street: String,
    pub street2: String,
    pub city: String,
    pub state: String,
    pub zip: String,
    pub country: String,
    pub phone: String,
    pub email: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Card {
    pub id: String,
    pub name: String,
    /// The card number, encrypted (hex). Never sent to a page until the user picks the card.
    pub number: String,
    pub last4: String,
    pub brand: String,
    pub exp_month: String,
    pub exp_year: String,
    pub nickname: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct File {
    addresses: Vec<Address>,
    cards: Vec<Card>,
}

pub struct Autofill {
    path: PathBuf,
    file: File,
}

/// The card network, from the first digits.
pub fn brand(number: &str) -> &'static str {
    let n: String = number.chars().filter(char::is_ascii_digit).collect();
    let p2: u32 = n.get(..2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let p4: u32 = n.get(..4).and_then(|s| s.parse().ok()).unwrap_or(0);
    if n.starts_with('4') {
        "Visa"
    } else if (51..=55).contains(&p2) || (2221..=2720).contains(&p4) {
        "Mastercard"
    } else if p2 == 34 || p2 == 37 {
        "American Express"
    } else if n.starts_with("6011") || n.starts_with("65") || (644..=649).contains(&(p4 / 10)) {
        "Discover"
    } else if (3528..=3589).contains(&p4) {
        "JCB"
    } else if p2 == 36 || p2 == 38 || (300..=305).contains(&(p4 / 10)) {
        "Diners Club"
    } else {
        "Card"
    }
}

/// The Luhn check every real card number passes (catches typos).
pub fn luhn_ok(number: &str) -> bool {
    let digits: Vec<u32> = number.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(12..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| if i % 2 == 1 { let x = d * 2; if x > 9 { x - 9 } else { x } } else { d })
        .sum();
    sum % 10 == 0
}

fn clip(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

impl Autofill {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("autofill.json");
        let file = fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Self { path, file }
    }

    fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(&self.file) {
            let tmp = self.path.with_extension("tmp");
            if fs::write(&tmp, text).is_ok() {
                let _ = fs::rename(&tmp, &self.path);
            }
        }
    }

    pub fn addresses(&self) -> &[Address] {
        &self.file.addresses
    }

    /// The cards without their numbers (only the last 4 digits), for pages and the picker.
    pub fn cards_public(&self) -> Vec<Value> {
        self.file
            .cards
            .iter()
            .map(|c| {
                json!({"id": c.id, "name": c.name, "last4": c.last4, "brand": c.brand,
                       "expMonth": c.exp_month, "expYear": c.exp_year, "nickname": c.nickname})
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.file.addresses.is_empty() && self.file.cards.is_empty()
    }

    pub fn save_address(&mut self, v: &Value) {
        let f = |k: &str| clip(v.get(k).and_then(Value::as_str).unwrap_or(""), 200);
        let mut a = Address {
            id: f("id"),
            name: f("name"),
            org: f("org"),
            street: f("street"),
            street2: f("street2"),
            city: f("city"),
            state: f("state"),
            zip: f("zip"),
            country: f("country"),
            phone: f("phone"),
            email: f("email"),
        };
        if a.name.is_empty() && a.street.is_empty() && a.email.is_empty() && a.phone.is_empty() {
            return;
        }
        match self.file.addresses.iter_mut().find(|x| !a.id.is_empty() && x.id == a.id) {
            Some(existing) => *existing = a,
            None => {
                a.id = crate::random_token();
                self.file.addresses.push(a);
            }
        }
        self.save();
    }

    pub fn delete_address(&mut self, id: &str) {
        self.file.addresses.retain(|a| a.id != id);
        self.save();
    }

    /// Adds or changes a card. An empty `number` when editing keeps the saved one.
    pub fn save_card(&mut self, v: &Value) -> Result<(), String> {
        let f = |k: &str| clip(v.get(k).and_then(Value::as_str).unwrap_or(""), 60);
        let id = f("id");
        let digits: String = f("number").chars().filter(char::is_ascii_digit).collect();
        let month: String = f("expMonth").chars().filter(char::is_ascii_digit).collect();
        let mut year: String = f("expYear").chars().filter(char::is_ascii_digit).collect();
        if year.len() == 2 {
            year = format!("20{year}");
        }
        let month = match month.parse::<u32>() {
            Ok(m @ 1..=12) => format!("{m:02}"),
            _ if month.is_empty() => String::new(),
            _ => return Err("The expiry month should be 1 to 12.".into()),
        };
        let existing = self.file.cards.iter().position(|c| !id.is_empty() && c.id == id);
        if digits.is_empty() && existing.is_none() {
            return Err("Enter the card number.".into());
        }
        if !digits.is_empty() && !luhn_ok(&digits) {
            return Err("That card number doesn't look right. Check it for typos.".into());
        }
        let mut card = existing.map(|i| self.file.cards[i].clone()).unwrap_or_default();
        if !digits.is_empty() {
            card.number = crate::passwords::encrypt(&digits).ok_or("Couldn't encrypt the card number.")?;
            card.last4 = digits[digits.len() - 4..].to_string();
            card.brand = brand(&digits).to_string();
        }
        card.name = f("name");
        card.exp_month = month;
        card.exp_year = year;
        card.nickname = f("nickname");
        match existing {
            Some(i) => self.file.cards[i] = card,
            None => {
                card.id = crate::random_token();
                self.file.cards.push(card);
            }
        }
        self.save();
        Ok(())
    }

    pub fn delete_card(&mut self, id: &str) {
        self.file.cards.retain(|c| c.id != id);
        self.save();
    }

    /// The card's details for filling a form, number included (decrypted).
    pub fn card_for_fill(&self, id: &str) -> Option<Value> {
        let c = self.file.cards.iter().find(|c| c.id == id)?;
        let number = crate::passwords::decrypt(&c.number)?;
        Some(json!({"name": c.name, "number": number, "expMonth": c.exp_month, "expYear": c.exp_year}))
    }
}

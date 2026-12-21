//! The things a record can be played on, and what each one calls its parts.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Player {
    #[default]
    Turntable,
    Walkman,
    Cd,
    Boombox,
}

pub struct Words {
    /// As it's saved in the settings.
    pub key: &'static str,
    pub name: &'static str,
    /// In the middle of a sentence.
    pub the: &'static str,
    pub empty: &'static str,
    pub put: &'static str,
    pub on: &'static str,
    pub take: &'static str,
}

impl Player {
    pub const ALL: [Player; 4] = [Player::Turntable, Player::Walkman, Player::Cd, Player::Boombox];

    pub fn words(self) -> Words {
        let (put, take) = ("Put it in", "Take it out");
        match self {
            Player::Turntable => Words {
                key: "turntable",
                name: "Turntable",
                the: "the turntable",
                empty: "Nothing on the platter",
                put: "Put it on",
                on: "On the platter",
                take: "Take it off",
            },
            Player::Walkman => Words {
                key: "walkman",
                name: "Walkman",
                the: "the Walkman",
                empty: "No tape in the Walkman",
                put,
                on: "In the Walkman",
                take,
            },
            Player::Cd => Words {
                key: "cd",
                name: "CD player",
                the: "the CD player",
                empty: "No disc in the player",
                put,
                on: "In the CD player",
                take,
            },
            Player::Boombox => Words {
                key: "boombox",
                name: "Boombox",
                the: "the boombox",
                empty: "No tape in the boombox",
                put,
                on: "In the boombox",
                take,
            },
        }
    }

    pub fn named(key: &str) -> Self {
        Self::ALL.into_iter().find(|p| p.words().key == key).unwrap_or_default()
    }
}

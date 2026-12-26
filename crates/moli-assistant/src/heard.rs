//! What a transcription can be trusted with. Speech to text writes the
//! nearest words it knows, and a model that takes them at their word orders
//! something nobody asked for. So a spoken turn acts only when the person's
//! words ask for it (`asked`, `held_back`), and an order that failed is never
//! told as done (`truthful`). After Moli OS upstream (#506), without what
//! needs a cloud transcription: this one may be the house's own Whisper.

use serde_json::{Value as Json, json};

use super::{Action, Message, Role, Run, word_list};

/// A confirmation (« oui, vas-y ») is this short.
const MAX_YES_WORDS: usize = 6;
/// An answer to Moli's question (« celle du salon ») is this short.
const MAX_ANSWER_WORDS: usize = 8;

/// What a person's words ask for, as the safety nets read it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Asked {
    /// Something to show.
    pub show: bool,
    /// Something to do now.
    pub act: bool,
    /// Something to do later, or whenever something happens.
    pub automate: bool,
}

/// The words of `text`, lowercase, one space around each. Accents stay:
/// « allume » is an order, « allumé » tells how things are.
fn padded(text: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    format!(" {} ", words.join(" "))
}

fn has(said: &str, key: &str) -> bool {
    word_list(key).iter().any(|w| said.contains(&padded(w)))
}

fn starts(said: &str, key: &str) -> bool {
    word_list(key).iter().any(|w| said.starts_with(&padded(w)))
}

/// A question about how things are, and nothing else: « quelle température il
/// fait ? », not « quelle température il fait, et allume la lampe ».
fn only_asks(said: &str) -> bool {
    starts(said, "assistant.asks.question") && !has(said, "assistant.asks.compound")
}

fn act_now(said: &str) -> bool {
    // « Fais voir » and « je veux voir » ask for the screen, not for an order.
    let mut rest = said.to_owned();
    for shown in word_list("assistant.asks.show") {
        rest = rest.replace(&padded(&shown), " ");
    }
    !only_asks(said)
        && (has(&rest, "assistant.asks.act") || starts(&rest, "assistant.asks.act_first"))
}

fn act_later(said: &str) -> bool {
    has(said, "assistant.asks.automate")
        || said
            .split(' ')
            .any(|w| w.starts_with(|c: char| c.is_ascii_digit()))
}

/// What the last thing said asks for, in the light of the conversation:
/// « oui » to Moli's question, « et la cuisine aussi » after an order.
pub(crate) fn asked(messages: &[Message]) -> Asked {
    let mut before = Asked::default();
    let mut questioned = false;
    // « Shall I turn on the floor lamp or the bedside one? »: its name alone
    // (« the floor lamp ») is the order.
    let mut offered = false;
    for message in messages {
        if message.role == Role::Assistant {
            questioned = message.content.trim_end().ends_with('?');
            offered = questioned && has(&padded(&message.content), "assistant.asks.act");
            continue;
        }
        let said = padded(&message.content);
        let count = said.split_whitespace().count();
        let refused = starts(&said, "assistant.asks.no");
        let yes = questioned && count <= MAX_YES_WORDS && starts(&said, "assistant.asks.yes");
        let goes_on = !refused
            && !only_asks(&said)
            && ((questioned && count <= MAX_ANSWER_WORDS) || has(&said, "assistant.asks.follow"));
        before = Asked {
            show: has(&said, "assistant.asks.show") || (goes_on && before.show),
            act: act_now(&said) || yes || (goes_on && (before.act || offered)),
            automate: act_later(&said) || yes || (goes_on && before.automate),
        };
        questioned = false;
        offered = false;
    }
    before
}

/// Whether `tool` is held back: the turn was heard, and the words do not ask
/// for what it does.
pub(crate) fn held_back(tool: &str, run: &Run) -> bool {
    run.spoken
        && match tool {
            "set" | "ambiance" => !run.asked.act,
            "automation" => !run.asked.automate,
            "change_automation" => !run.asked.act && !run.asked.automate,
            _ => false,
        }
}

/// An order that failed is told as failed: the model said « already on » of an
/// order the house had refused. One that may have been carried out is told as
/// such, neither done nor failed.
pub(crate) fn truthful(reply: String, actions: &[Action]) -> String {
    let names = |status: &str| {
        let mut names: Vec<&str> = Vec::new();
        for action in actions.iter().filter(|a| a.status == status) {
            if action.device != "?" && !names.contains(&action.device.as_str()) {
                names.push(&action.device);
            }
        }
        names
    };
    let done = names("done");
    // Tried again on the right point of the same device: it worked.
    let left = |status: &str| -> Vec<&str> {
        names(status)
            .into_iter()
            .filter(|name| !done.contains(name))
            .collect()
    };
    let (failed, unsure) = (left("failed"), left("unsure"));
    let nowhere = done.is_empty()
        && actions
            .iter()
            .any(|a| a.status == "failed" && a.device == "?");
    let lower = reply.to_lowercase();
    let says = |key: &str| word_list(key).iter().any(|w| lower.contains(w.as_str()));
    let hides_failure = (nowhere || !failed.is_empty()) && !says("assistant.asks.admits");
    let hides_doubt = !unsure.is_empty() && !says("assistant.asks.doubts");
    if !hides_failure && !hides_doubt {
        return reply;
    }
    // The reply says what is not so (« it's on »): it is not kept beside.
    let mut told = Vec::new();
    if !failed.is_empty() && !done.is_empty() {
        told.push(moli_i18n::tr!(
            "assistant.reply.partly_failed",
            done = done.join(", "),
            failed = failed.join(", ")
        ));
    } else if !failed.is_empty() {
        told.push(moli_i18n::tr!(
            "assistant.reply.failed",
            devices = failed.join(", ")
        ));
    } else if nowhere {
        told.push(moli_i18n::tr!("assistant.reply.no_such_device"));
    } else if !done.is_empty() {
        told.push(moli_i18n::tr!(
            "assistant.reply.done_for",
            devices = done.join(", ")
        ));
    }
    if !unsure.is_empty() {
        told.push(moli_i18n::tr!(
            "assistant.reply.unsure",
            devices = unsure.join(", ")
        ));
    }
    if actions.iter().any(|a| a.status == "held") {
        told.push(reply);
    }
    told.join(" ")
}

/// Most of what was heard is in another alphabet: the transcription took the
/// room for Russian or Chinese (7 Nov. 2026: « Семакия пишет », « 你都好食 »).
/// The house speaks French or English: nobody spoke to Moli.
pub(crate) fn foreign_script(text: &str) -> bool {
    let latin = |c: char| {
        c.is_ascii_alphabetic() || matches!(c, '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}')
    };
    let (letters, latins) = text
        .chars()
        .filter(|c| c.is_alphabetic())
        .fold((0usize, 0usize), |(all, l), c| {
            (all + 1, l + usize::from(latin(c)))
        });
    letters > 0 && latins * 2 < letters
}

/// What the model is told instead of the tool's result.
pub(crate) fn not_asked() -> Json {
    json!({
        "status": "not_done",
        "note": moli_i18n::tr!("assistant.asks.not_asked"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(lines: &[&str]) -> Vec<Message> {
        // The person speaks first and last.
        lines
            .iter()
            .enumerate()
            .map(|(i, text)| Message {
                role: if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                },
                content: (*text).to_owned(),
            })
            .collect()
    }

    fn last(lines: &[&str]) -> Asked {
        asked(&conversation(lines))
    }

    #[test]
    fn an_order_is_asked_in_words() {
        for said in [
            "Allume le salon.",
            "Tu peux éteindre la cuisine ?",
            "Est-ce que tu peux fermer les volets ?",
            "Éteint la lumière.",
            "Mets la télé sur la une",
            "Desactive l'alarme",
            "Demarre l'aspirateur",
            "Plus fort !",
            "Descends les volets de la cuisine",
            "Dis à la cuisine qu'on mange",
            "Mets l'ambiance cinéma",
            "Je voudrais de la musique",
            "Quelle température il fait, et allume la lampe",
        ] {
            assert!(last(&[said]).act, "{said}");
        }
        for said in [
            "Montre la carte et ses agents.",
            "Fais voir le salon",
            "Quelle température il fait dans la cuisine ?",
            "La lumière du salon est allumée ?",
            "Le portail est fermé ?",
            "Oui, bon bah sinon on va continuer, quoi.",
            "Pourquoi la lampe s'allume toute seule ?",
        ] {
            assert!(!last(&[said]).act, "{said}");
        }
    }

    #[test]
    fn an_automation_needs_a_moment_or_a_cause() {
        for said in [
            "Chaque soir, ferme les volets",
            "Préviens-moi si la porte s'ouvre",
            "Allume la lampe à 18h30",
            "Quand je rentre, allume l'entrée",
        ] {
            assert!(last(&[said]).automate, "{said}");
        }
        for said in [
            "Montre la carte et ses agents.",
            "Fait une carte montrant les zonages des personnes.",
        ] {
            assert!(!last(&[said]).automate, "{said}");
        }
    }

    #[test]
    fn the_conversation_carries_the_request() {
        assert!(last(&["Il fait sombre", "Tu veux que j'allume le salon ?", "Oui"]).act);
        let which = "Tu veux que j'allume le lampadaire ou la lampe du buffet ?";
        assert!(last(&["Il fait sombre", which, "Le lampadaire."]).act);
        for said in ["Non, aucune", "Quelle lampe ?"] {
            assert!(!last(&["Il fait sombre", which, said]).act, "{said}");
        }
        assert!(!last(&["Montre la carte", "Tu veux voir quelle carte ?", "Le salon"]).act);
        assert!(last(&["Allume la lampe", "Laquelle ?", "Celle du salon"]).act);
        assert!(last(&["Allume le salon", "C'est allumé.", "Et la cuisine aussi"]).act);
        assert!(
            !last(&[
                "Il fait sombre",
                "Tu veux que j'allume le salon ?",
                "Non merci"
            ])
            .act
        );
        assert!(!last(&["Allume le salon", "C'est allumé.", "Oui"]).act);
        assert!(
            !last(&[
                "Allume le salon",
                "C'est allumé.",
                "Et quelle température il fait ?"
            ])
            .act
        );
        assert!(!last(&["Allume le salon", "C'est allumé.", "Il fait bon ici"]).act);
    }

    #[test]
    fn the_screen_is_asked_for() {
        for said in [
            "Montre la carte Entrées",
            "Affiche la météo",
            "Fais voir le jardin",
        ] {
            assert!(last(&[said]).show, "{said}");
        }
        assert!(!last(&["Allume le salon"]).show);
    }

    fn action(device: &str, status: &'static str) -> Action {
        Action {
            point: moli_core::PointId::from("fake:x/on"),
            device: device.into(),
            value: json!(true),
            status,
            request: None,
            reason: None,
            error: None,
        }
    }

    #[test]
    fn a_failure_is_never_told_as_done() {
        let claimed = || "Les détections sont déjà actives.".to_owned();
        let told = truthful(claimed(), &[action("Serveur", "failed")]);
        assert!(
            told.contains("Serveur") && !told.contains("actives"),
            "{told}"
        );
        let admitted = "Je n'ai pas réussi à joindre la lampe.".to_owned();
        assert_eq!(
            truthful(admitted.clone(), &[action("Lampe", "failed")]),
            admitted
        );
        // The second try, on the right point, worked.
        assert_eq!(
            truthful(
                claimed(),
                &[action("Caméra", "failed"), action("Caméra", "done")]
            ),
            claimed()
        );
        let both = truthful(
            claimed(),
            &[action("Lampe", "done"), action("Volet", "failed")],
        );
        assert!(both.contains("Lampe") && both.contains("Volet"), "{both}");
        assert!(!truthful(claimed(), &[action("?", "failed")]).contains("actives"));
        assert_eq!(truthful(claimed(), &[]), claimed());
        // It may have gone through: neither done nor failed.
        let mixed = truthful(
            claimed(),
            &[action("Lampe", "done"), action("Portail", "unsure")],
        );
        assert!(
            mixed.contains("Lampe") && mixed.contains("Portail") && mixed.contains("vérifie"),
            "{mixed}"
        );
        let doubted = "Je n'ai pas eu de retour du portail, vérifie.".to_owned();
        assert_eq!(
            truthful(doubted.clone(), &[action("Portail", "unsure")]),
            doubted
        );
    }

    #[test]
    fn another_alphabet_is_not_the_house_speaking() {
        for heard in ["Семакия пишет.", "你都好食", "Ащё! Ащё! Ламезика!", "بويي"]
        {
            assert!(foreign_script(heard), "{heard}");
        }
        for heard in [
            "Allume en bas.",
            "Ja, dit is Tommie, ik antwoord.",
            "Ça a été éteint à 20 h ?",
            "",
            "1 2 3",
        ] {
            assert!(!foreign_script(heard), "{heard}");
        }
    }
}

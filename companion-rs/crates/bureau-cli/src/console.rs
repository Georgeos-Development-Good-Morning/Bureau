//! What the commands that talk to a person (pair, update, self-update) say and ask, behind one
//! small trait so a test can play the person.

use std::io::{BufRead, Write};

pub trait Console: Send {
    /// Shows `prompt` without a newline and returns the line typed (empty at end of input).
    fn ask(&mut self, prompt: &str) -> String;
    fn say(&mut self, line: &str);
    /// A line that is rewritten in place (upload progress).
    fn progress(&mut self, text: &str);
}

pub struct Stdio;

impl Console for Stdio {
    fn ask(&mut self, prompt: &str) -> String {
        print!("{prompt}");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        line.trim_end_matches(['\r', '\n']).to_string()
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
    }

    fn progress(&mut self, text: &str) {
        print!("\r{text}   ");
        let _ = std::io::stdout().flush();
    }
}

/// A person who types the answers they were given, in order, and a record of what was said.
#[cfg(test)]
#[derive(Default)]
pub struct Script {
    pub answers: std::collections::VecDeque<String>,
    pub asked: Vec<String>,
    pub said: Vec<String>,
    pub progressed: Vec<String>,
}

#[cfg(test)]
impl Script {
    pub fn typing(answers: &[&str]) -> Self {
        Self {
            answers: answers.iter().map(|a| a.to_string()).collect(),
            ..Self::default()
        }
    }

    pub fn output(&self) -> String {
        self.said.join("\n")
    }
}

#[cfg(test)]
impl Console for Script {
    fn ask(&mut self, prompt: &str) -> String {
        self.asked.push(prompt.to_string());
        self.answers.pop_front().unwrap_or_default()
    }

    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }

    fn progress(&mut self, text: &str) {
        self.progressed.push(text.to_string());
    }
}

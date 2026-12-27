//! Asking a language model for a script.
//!
//! The model sees the owner's request and the tool signatures. It never sees
//! a tool result, so nothing a tool returns can change which steps exist.

use std::fmt::Write as _;

use crate::catalog::{signature, Catalog};

pub fn system_prompt(catalog: &Catalog) -> String {
    let mut prompt = String::from(
        "You write short scripts that call tools. Reply with one script and nothing else.\n\
         \n\
         Rules:\n\
         - Call a tool as app.action(arguments), exactly as listed below.\n\
         - Keep a result with let. Read one field of it with name.field.\n\
         - End with return.\n\
         - There is no arithmetic, no if, no loop, no string building, no list index.\n\
         - Parameters inside #{...} are optional. Leave them out unless needed.\n\
         - Use values from the request exactly. Never invent a value a tool can return.\n\
         \n\
         Example. Tools:\n\
         library.find(title: string) -> {book_id: string, shelf: integer}\n\
         library.reserve(book_id: string, days: integer) -> {reservation: string}\n\
         Request: Reserve Dune for 5 days.\n\
         Script:\n\
         let book = library.find(\"Dune\");\n\
         let reservation = library.reserve(book.book_id, 5);\n\
         return reservation;\n\
         \n\
         Tools you can use now:\n",
    );
    for (alias, tool) in &catalog.tools {
        let summary = tool.description.lines().next().unwrap_or_default();
        let _ = writeln!(prompt, "{} // {summary}", signature(alias, tool));
    }
    prompt
}

pub fn correction(error: &str) -> String {
    format!("That script was not accepted: {error}\nReply with the corrected script only.")
}

/// The script in a model reply: without a reasoning block or a code fence.
pub fn script(reply: &str) -> String {
    let reply = reply
        .rsplit_once("</think>")
        .map_or(reply, |(_, answer)| answer)
        .trim();
    let Some((_, fenced)) = reply.split_once("```") else {
        return reply.into();
    };
    let body = fenced.split_once("```").map_or(fenced, |(body, _)| body);
    // The rest of the opening line names a language.
    body.split_once('\n')
        .map_or(body, |(_, code)| code)
        .trim()
        .into()
}

use super::*;

fn options(docs: Docs) -> Options {
    Options { docs, keep_lines: false, hover_lines: false }
}

fn keep_lines(docs: Docs) -> Options {
    Options { docs, keep_lines: true, hover_lines: false }
}

fn hover_lines(keep_lines: bool) -> Options {
    Options { docs: Docs::Summary, keep_lines, hover_lines: true }
}

fn summary(line: u32, text: &str) -> Summary {
    Summary { line, text: text.to_owned() }
}

/// The 1-based line of the first line of `source` that starts with `start` once trimmed.
fn line_of(source: &str, start: &str) -> u32 {
    let index = source.lines().position(|line| line.trim_start().starts_with(start)).expect(start);
    u32::try_from(index).unwrap() + 1
}

fn line_count(text: &str) -> usize {
    text.split('\n').count()
}

#[test]
fn a_block_above_a_declaration_becomes_its_summary_line() {
    let source = "\
local Server = {}

--[=[
\tWaits for the player's data.

\tLonger text that only the docs site shows.

\t@param player Player
\t@yields
]=]
function Server.WaitReady(player: Player)
end

return Server
";
    let line = line_of(source, "function Server.WaitReady");
    let packed = pack(source, &[summary(line, "Waits for the player's data.")], &options(Docs::Summary)).unwrap();
    assert_eq!(
        packed.text,
        "\
local Server = {}

--- Waits for the player's data.
function Server.WaitReady(player: Player)
end

return Server
"
    );
    assert_eq!(packed.stats.doc_comments, 1);
    assert_eq!(packed.stats.removed, 1);
    assert_eq!(packed.stats.summaries, 1);

    let stripped = pack(source, &[summary(line, "Waits for the player's data.")], &options(Docs::Strip)).unwrap();
    assert_eq!(stripped.text, "local Server = {}\n\nfunction Server.WaitReady(player: Player)\nend\n\nreturn Server\n");
    assert_eq!(stripped.stats.summaries, 0);

    let full = pack(source, &[], &options(Docs::Full)).unwrap();
    assert_eq!(full.text, source);
    assert_eq!(full.stats.removed, 0);
}

#[test]
fn a_triple_dash_run_keeps_one_line() {
    let source = "\
local M = {}

--- Adds two numbers.
---
--- More about it.
--- @param a number
function M.Add(a: number, b: number): number
\treturn a + b
end

--- Subtracts.
function M.Sub(a: number, b: number): number
\treturn a - b
end

return M
";
    let summaries = [
        summary(line_of(source, "function M.Add"), "Adds two numbers."),
        summary(line_of(source, "function M.Sub"), "Subtracts."),
    ];
    let packed = pack(source, &summaries, &options(Docs::Summary)).unwrap();
    assert_eq!(
        packed.text,
        "\
local M = {}

--- Adds two numbers.
function M.Add(a: number, b: number): number
\treturn a + b
end

--- Subtracts.
function M.Sub(a: number, b: number): number
\treturn a - b
end

return M
"
    );
    // The second run is already the summary line, so it is not counted as removed.
    assert_eq!((packed.stats.doc_comments, packed.stats.removed, packed.stats.summaries), (2, 1, 2));
}

#[test]
fn a_block_with_a_summary_group_below_it() {
    // The layout `gloss inline` writes in split mode.
    let source = "\
--[=[
\t@within Server
\tThe long text.
]=]
--- Flushes the queue.
--- @within Server
function Server.Flush()
end
";
    let line = line_of(source, "function Server.Flush");
    let packed = pack(source, &[summary(line, "Flushes the queue.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "--- Flushes the queue.\nfunction Server.Flush()\nend\n");
    assert_eq!(packed.stats.removed, 2, "the block, and the group cut down to its summary line");
}

#[test]
fn a_hover_line_that_says_the_same_becomes_the_summary_line() {
    let source = "\
--[=[
\tStarts the server.

\t@server
]=]
-- Starts the server
function Server.Start()
end
";
    let line = line_of(source, "function Server.Start");
    let packed = pack(source, &[summary(line, "Starts the server.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "--- Starts the server.\nfunction Server.Start()\nend\n");
    assert_eq!(packed.stats.hover_lines, 1);

    // The first sentence of a longer summary counts too.
    let packed = pack(source, &[summary(line, "Starts the server. It yields.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "--- Starts the server. It yields.\nfunction Server.Start()\nend\n");

    // Stripped, the note stays: it is not a doc comment.
    let stripped = pack(source, &[summary(line, "Starts the server.")], &options(Docs::Strip)).unwrap();
    assert_eq!(stripped.text, "-- Starts the server\nfunction Server.Start()\nend\n");
}

#[test]
fn a_hover_line_below_a_block_keeps_its_words() {
    let source = "\
--[=[
\tStarts the server: binds the remotes, then loads every profile.

\t@yields
]=]
-- Boots the server side.
function Server.Start()
end
";
    let line = line_of(source, "function Server.Start");
    let summaries = [summary(line, "Starts the server: binds the remotes, then loads every profile.")];
    let packed = pack(source, &summaries, &hover_lines(false)).unwrap();
    assert_eq!(packed.text, "--- Boots the server side.\nfunction Server.Start()\nend\n");
    assert_eq!(packed.stats.hover_lines, 1);
    assert_eq!(packed.stats.summaries, 1);

    // Without the option, the note stays.
    let packed = pack(source, &summaries, &options(Docs::Summary)).unwrap();
    assert_eq!(
        packed.text,
        "-- Boots the server side.\n--- Starts the server: binds the remotes, then loads every profile.\n\
         function Server.Start()\nend\n"
    );
    assert_eq!(packed.stats.hover_lines, 0);
}

#[test]
fn a_note_that_differs_from_the_summary_stays() {
    // Below a block with no prose, a note is a note.
    let source = "\
--[=[
\t@within Server
\t@function Start
]=]
-- Keep in step with Client.Start.
function Server.Start()
end
";
    let line = line_of(source, "function Server.Start");
    let packed = pack(source, &[summary(line, "Starts the server.")], &options(Docs::Summary)).unwrap();
    assert_eq!(
        packed.text,
        "-- Keep in step with Client.Start.\n--- Starts the server.\nfunction Server.Start()\nend\n"
    );
    assert_eq!(packed.stats.hover_lines, 0);
    assert!(has_prose("--[=[\n\tStarts.\n]=]") && has_prose("--[==[ Starts. ]==]"));
    assert!(!has_prose("--[=[\n\t@within Server\n\t.Name string -- the name\n]=]") && !has_prose("--[=[]=]"));
    assert!(says_same("Starts the `server`", "Starts the server."));
    assert!(!says_same("Keep in step with Client.Start.", "Starts the server."));
    assert!(!says_same("", ""));
}

#[test]
fn an_inline_block_keeps_its_line_breaks() {
    let source = "\
local Server = setmetatable({}, --[=[
\t@class Server
\tThe server half.
]=] {
\t__index = function(_, key)
\t\treturn key --[=[ @within Server @prop Key string ]=]
\tend,
})
local x = 1 --- a trailing doc
return--[=[x]=]Server
";
    let packed = pack(source, &[], &options(Docs::Strip)).unwrap();
    assert_eq!(
        packed.text,
        "\
local Server = setmetatable({},


{
\t__index = function(_, key)
\t\treturn key
\tend,
})
local x = 1
return Server
"
    );
    assert_eq!(line_count(&packed.text), line_count(source));
    assert_eq!(packed.stats.removed, 4);
}

#[test]
fn comment_like_text_in_strings_is_kept() {
    let source = r#"local a = "--[=[ not a comment ]=]"
local b = '--- nor this'
local c = [[
--- a long string
--[=[ with a block ]=]
]]
local d = [==[
]=]
]==]
local e = `--- {a} --[=[`
--- A real doc.
local f = 1
return { a, b, c, d, e, f }
"#;
    let packed = pack(source, &[], &options(Docs::Strip)).unwrap();
    assert_eq!(packed.text, source.replace("--- A real doc.\n", ""));
    let packed = pack(source, &[summary(line_of(source, "local f"), "F.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, source.replace("--- A real doc.\n", "--- F.\n"));
}

#[test]
fn crlf_files_keep_their_line_endings() {
    let source = "local M = {}\r\n\r\n--[=[\r\n\tDoes it.\r\n]=]\r\nfunction M.Do()\r\nend\r\n\r\nreturn M\r\n";
    let line = line_of(source, "function M.Do");
    let packed = pack(source, &[summary(line, "Does it.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "local M = {}\r\n\r\n--- Does it.\r\nfunction M.Do()\r\nend\r\n\r\nreturn M\r\n");
    let stripped = pack(source, &[], &keep_lines(Docs::Strip)).unwrap();
    assert_eq!(stripped.text, "local M = {}\r\n\r\n\r\n\r\n\r\nfunction M.Do()\r\nend\r\n\r\nreturn M\r\n");

    // Mixed endings: each line keeps its own; a new line takes the one below it.
    let mixed = "local M = {}\n--- Does it.\r\n--- @within M\r\nfunction M.Do()\r\nend\nreturn M\n";
    let line = line_of(mixed, "function M.Do");
    let packed = pack(mixed, &[summary(line, "Does it all.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "local M = {}\n--- Does it all.\r\nfunction M.Do()\r\nend\nreturn M\n");
}

#[test]
fn directives_and_notes_stay() {
    let source = "\
--!strict
--!native
--!optimize 2
-- selene: allow(unused_variable)
--[[
\tA maintainer's note.
]]
---------------------------------------------------------------
--- @class Lib
local Lib = {}

-- services
local x = 1 -- why x is 1

return Lib
";
    let packed = pack(source, &[], &options(Docs::Strip)).unwrap();
    assert_eq!(packed.text, source.replace("--- @class Lib\n", ""));
    // With a summary on `Lib`, the separator line above stays where it is.
    let line = line_of(source, "local Lib");
    let packed = pack(source, &[summary(line, "The library.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, source.replace("--- @class Lib\n", "--- The library.\n"));
}

#[test]
fn keep_lines_keeps_every_line_number() {
    let source = "\
local Server = {}

--[=[
\tWaits.

\t@yields
]=]
-- Waits for it.
function Server.Wait()
end

--[=[
\t@within Server
\t@function Placed
\tPlaced by its tags.
]=]

local y = 2
function Server.Placed()
end

return Server
";
    let wait = line_of(source, "function Server.Wait");
    let placed = line_of(source, "function Server.Placed");
    let summaries = [summary(wait, "Waits."), summary(placed, "Placed by its tags.")];
    let packed = pack(source, &summaries, &keep_lines(Docs::Summary)).unwrap();
    assert_eq!(line_count(&packed.text), line_count(source));
    // The note moves up a line; `Placed` has code right above it, so no line to take.
    assert_eq!(
        packed.text,
        "\
local Server = {}





-- Waits for it.
--- Waits.
function Server.Wait()
end







local y = 2
function Server.Placed()
end

return Server
"
    );
    assert_eq!(packed.stats.no_room, [placed]);
    assert_eq!(packed.stats.summaries, 1);
    let source_lines: Vec<&str> = source.split('\n').collect();
    let packed_lines: Vec<&str> = packed.text.split('\n').collect();
    assert_eq!(source_lines[wait as usize - 1], packed_lines[wait as usize - 1]);
    assert_eq!(source_lines[placed as usize - 1], packed_lines[placed as usize - 1]);

    // As a hover line, the note becomes the summary line on its own line.
    let hovered = pack(source, &summaries, &hover_lines(true)).unwrap();
    assert_eq!(line_count(&hovered.text), line_count(source));
    assert!(hovered.text.contains("\n\n--- Waits for it.\nfunction Server.Wait()"), "{}", hovered.text);
    assert!(!hovered.text.contains("-- Waits for it.\n--- Waits."), "{}", hovered.text);

    // Without --keep-lines, both get their line.
    let packed = pack(source, &summaries, &options(Docs::Summary)).unwrap();
    assert!(packed.stats.no_room.is_empty());
    assert!(packed.text.contains("local y = 2\n--- Placed by its tags.\nfunction Server.Placed()"), "{}", packed.text);
}

#[test]
fn keep_lines_takes_a_blank_line_or_a_same_hover_line() {
    let source = "local a = 1\n\nfunction A()\nend\n-- Does B.\nfunction B()\nend\n";
    let summaries = [summary(3, "Does A."), summary(6, "Does B.")];
    let packed = pack(source, &summaries, &keep_lines(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "local a = 1\n--- Does A.\nfunction A()\nend\n--- Does B.\nfunction B()\nend\n");
    assert_eq!(packed.stats.hover_lines, 1);
}

#[test]
fn blank_lines_are_not_left_doubled() {
    let source = "\
local Net = {}

--[=[
\t@class Server
]=]

--[=[
\t@within Server
\t@prop Version string
]=]

local Server = {}
--- @within Server
--- @function Ghost

return Net
";
    let packed = pack(source, &[], &options(Docs::Strip)).unwrap();
    assert_eq!(packed.text, "local Net = {}\n\nlocal Server = {}\n\nreturn Net\n");

    let at_end = "return {}\n\n--[=[\n\t@class X\n]=]\n";
    assert_eq!(pack(at_end, &[], &options(Docs::Strip)).unwrap().text, "return {}\n");
    let at_start = "--[=[\n\t@class X\n]=]\n\nlocal X = {}\nreturn X\n";
    assert_eq!(pack(at_start, &[], &options(Docs::Strip)).unwrap().text, "local X = {}\nreturn X\n");
}

#[test]
fn fields_keep_their_first_paragraph() {
    let source = "\
export type Options = {
\t--- How long to wait, in seconds.
\t---
\t--- More about waiting.
\tTimeout: number?,
\t--[=[
\t\tWhether to force it.
\t]=]
\tForce: boolean?,
\t-- a note, not docs
\tRetries: number?,
}
return nil
";
    let packed = pack(source, &[], &options(Docs::Summary)).unwrap();
    assert_eq!(
        packed.text,
        "\
export type Options = {
\t--- How long to wait, in seconds.
\tTimeout: number?,
\t--- Whether to force it.
\tForce: boolean?,
\t-- a note, not docs
\tRetries: number?,
}
return nil
"
    );
    assert_eq!((packed.stats.summaries, packed.stats.fields), (2, 2));
    // An item's summary on the same line wins over the field's own.
    let line = line_of(source, "Timeout");
    let packed = pack(source, &[summary(line, "The timeout.")], &options(Docs::Summary)).unwrap();
    assert!(packed.text.contains("\t--- The timeout.\n\tTimeout"), "{}", packed.text);
    assert_eq!(packed.stats.fields, 1);
}

#[test]
fn pack_with_rewrites_field_summaries() {
    let source = "export type Options = {\n\t--- Waits, as [Net.Wait] does.\n\tTimeout: number?,\n\t--- Gone.\n\tForce: boolean?,\n}\n";
    // An empty text gives no line.
    let field = |line: u32, text: &str| match line {
        3 => text.replace("[Net.Wait]", "`Net.Wait`"),
        _ => String::new(),
    };
    let packed = pack_with(source, &[], &options(Docs::Summary), &field).unwrap();
    assert_eq!(packed.text, "export type Options = {\n\t--- Waits, as `Net.Wait` does.\n\tTimeout: number?,\n\tForce: boolean?,\n}\n");
    assert_eq!(packed.stats.fields, 1);
}

#[test]
fn a_byte_order_mark_stays() {
    let source = "\u{feff}--- @class X\nlocal X = {}\nreturn X\n";
    let packed = pack(source, &[summary(2, "The X.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "\u{feff}--- The X.\nlocal X = {}\nreturn X\n");
    let stripped = pack(source, &[], &options(Docs::Strip)).unwrap();
    assert_eq!(stripped.text, "\u{feff}local X = {}\nreturn X\n");
}

#[test]
fn a_file_that_does_not_parse_is_an_error() {
    let error = pack("local x = \n--- doc\nfunction (", &[], &options(Docs::Strip)).unwrap_err();
    assert!(matches!(error, Error::Parse { .. }), "{error:?}");
    assert!(error.to_string().starts_with("does not parse"), "{error}");
}

#[test]
fn summaries_on_lines_the_file_lacks_are_ignored() {
    let source = "local x = 1\nreturn x\n";
    let packed = pack(source, &[summary(0, "Zero."), summary(99, "Far."), summary(1, "  ")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, source);
    assert!(packed.stats.no_room.is_empty());
}

#[test]
fn summaries_go_on_one_line() {
    let source = "local x = 1\nreturn x\n";
    let packed = pack(source, &[summary(1, "Two\nlines,  one\r\nsummary.")], &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "--- Two lines, one summary.\nlocal x = 1\nreturn x\n");
}

#[test]
fn two_summaries_on_one_declaration_keep_the_first() {
    // A class block right above a type that another (unattached) block also documents.
    let source = "\
--[=[
\t@type Api Debug
\tThe diagnostics.
]=]

--[=[
\t@class Debug
\tStudio diagnostics.
]=]
export type Api = { Why: () -> () }
return nil
";
    let declaration = line_of(source, "export type Api");
    let wanted = [summary(declaration, "Studio diagnostics."), summary(declaration, "The diagnostics."), summary(declaration, "Studio diagnostics.")];
    let packed = pack(source, &wanted, &options(Docs::Summary)).unwrap();
    assert_eq!(packed.text, "--- Studio diagnostics.\nexport type Api = { Why: () -> () }\nreturn nil\n");
    assert_eq!(packed.stats.summaries, 1);
    assert_eq!(packed.stats.no_room, vec![declaration]);
}

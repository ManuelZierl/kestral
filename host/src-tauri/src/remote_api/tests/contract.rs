//! Writes and checks `host/src/lib/hostContract.ts`, the TypeScript view of
//! every host command: its arguments, result, progress events, and refresh
//! scopes, plus each Rust type those reach.
//!
//! The source is parsed rather than derived so that production code, and the
//! kernel's dependency list above all, stays untouched. `serde_derive_internals`
//! is serde's own attribute parser, so renames, tags, and defaults mean here
//! exactly what they mean to the derive. A shape this file cannot translate
//! faithfully panics; it is never approximated.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use heck::ToLowerCamelCase;
use serde_derive_internals::ast::{Container, Data, Field, Style};
use serde_derive_internals::attr::TagType;
use serde_derive_internals::{Ctxt, Derive};
use syn::{FnArg, GenericArgument, Item, Pat, PathArguments, ReturnType, Type, UseTree};

/// Host events with a fixed name, and the Rust type each one carries.
const EVENTS: &[(&str, &str)] = &[
    (crate::downloads::HOST_DOWNLOAD_EVENT, "HostDownloadEvent"),
    (super::HOST_STATE_CHANGED_EVENT, "HostStateChanged"),
    (super::CHROME_NOTICE_EVENT, "TrustedNoticeRecord"),
    (super::CHROME_OAUTH_EVENT, "OAuthPublicEvent"),
    (super::CHROME_REQUEST_EVENT, "ChromeRequest"),
    (super::CHROME_REQUEST_EXPIRED_EVENT, "u64"),
    (super::CHROME_REQUEST_RESOLVED_EVENT, "ResolvedRequest"),
];

/// A host command name and the state scopes it invalidates.
type Command = (String, Option<&'static [&'static str]>);

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the host crate is two levels below the repository root")
        .to_path_buf()
}

fn commands() -> Vec<Command> {
    super::tauri_command_handlers()
        .into_iter()
        .map(|command| {
            let scopes = super::state_change_scopes(&command);
            (command, scopes)
        })
        .collect()
}

#[test]
fn typescript_contract_matches_rust() {
    let path = repository().join("host/src/lib/hostContract.ts");
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    let current = generate(commands());
    if let Some((line, (old, new))) = committed
        .lines()
        .chain(std::iter::repeat("<end>"))
        .zip(current.lines().chain(std::iter::once("<end>")))
        .enumerate()
        .find(|(_, (old, new))| old != new)
    {
        panic!(
            "host/src/lib/hostContract.ts is stale at line {}:\n  committed: {old}\n  Rust now:  {new}\n\
             Regenerate it, then run `npm run check` in host/:\n  \
             cargo test -p host --lib write_typescript_contract -- --ignored",
            line + 1
        );
    }
}

#[test]
#[ignore = "writes host/src/lib/hostContract.ts"]
fn write_typescript_contract() {
    std::fs::write(
        repository().join("host/src/lib/hostContract.ts"),
        generate(commands()),
    )
    .unwrap();
}

#[test]
fn wire_types_follow_serde_attributes() {
    let source = syn::parse_str::<syn::File>(
        r#"
        #[derive(Serialize)]
        struct Written {
            #[serde(flatten)]
            base: Base,
            #[serde(skip_serializing_if = "Option::is_none")]
            omitted: Option<String>,
            nullable: Option<String>,
            choices: Vec<Choice>,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Base { base_id: String }
        #[derive(Serialize)]
        #[serde(tag = "kind", rename_all = "kebab-case")]
        enum Choice {
            NoneAtAll,
            Named { count: u32 },
            Wrapped(Base),
        }
        #[derive(Deserialize)]
        struct Read {
            #[serde(default)]
            defaulted: bool,
            optional: Option<u8>,
            #[serde(deserialize_with = "deserialize_required_option")]
            required: Option<u8>,
            plain: Plain,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Plain { FirstCase, Second(String) }
        "#,
    )
    .unwrap();
    let mut wire = Source::default();
    wire.items(source.items, &wire.host_root());
    let mut contract = Contract::new(&wire);
    let root = wire.host_root();
    for (name, direction) in [("Written", Direction::Written), ("Read", Direction::Read)] {
        contract.ty(&syn::parse_str(name).unwrap(), &root, direction, &[]);
    }
    assert_eq!(
        contract.reachable_types().join(""),
        r#"export interface Base {
  baseId: string;
}
export type Choice =
  | { kind: "none-at-all" }
  | { kind: "named"; count: number }
  | { kind: "wrapped"; baseId: string };
export type Plain =
  | "first_case"
  | { second: string };
export interface Read {
  defaulted?: boolean;
  optional?: number | null;
  required: number | null;
  plain: Plain;
}
export interface Written {
  baseId: string;
  omitted?: string;
  nullable: string | null;
  choices: Choice[];
}
"#
    );
}

fn generate(mut commands: Vec<Command>) -> String {
    let source = Source::load(&repository());
    let mut contract = Contract::new(&source);
    commands.sort();
    let mut scopes: BTreeSet<&str> = BTreeSet::new();
    let mut table = String::new();
    for (command, refreshes) in &commands {
        let refreshes = refreshes.unwrap_or_default();
        scopes.extend(refreshes);
        contract.command(&mut table, command, refreshes);
    }
    let mut events = String::new();
    for (event, payload) in EVENTS {
        let payload = syn::parse_str(payload).unwrap();
        let payload = contract.ty(&payload, &source.host_root(), Direction::Written, &[]);
        writeln!(events, "  {event:?}: {payload};").unwrap();
    }
    let types = contract.reachable_types();

    let mut out = String::from(
        "// Generated from the Rust commands and types. Do not edit: run\n\
         // `cargo test -p host --lib write_typescript_contract -- --ignored`.\n\n\
         import type { JsonObject, JsonValue } from \"./api\";\n\n",
    );
    let scopes: Vec<_> = scopes.iter().map(|scope| format!("{scope:?}")).collect();
    writeln!(
        out,
        "export type HostStateScope = {};\n",
        scopes.join(" | ")
    )
    .unwrap();
    writeln!(out, "export interface HostCommands {{\n{table}}}\n").unwrap();
    writeln!(out, "export interface HostEvents {{\n{events}}}").unwrap();
    for text in types {
        write!(out, "\n{text}").unwrap();
    }
    out
}

/// Which side of the wire a type is on, from the host's point of view.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Direction {
    Read,
    Written,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Uses {
    read: bool,
    written: bool,
}

/// A type definition and the module that declares it.
struct Definition {
    module: Vec<String>,
    item: Item,
}

#[derive(Default)]
struct Source {
    definitions: BTreeMap<String, Vec<Definition>>,
    /// Imported name -> full path, per module.
    imports: BTreeMap<Vec<String>, BTreeMap<String, Vec<String>>>,
    functions: BTreeMap<String, syn::Signature>,
}

impl Source {
    fn host_root(&self) -> Vec<String> {
        vec!["host_lib".into()]
    }

    fn load(repository: &Path) -> Self {
        let mut source = Self::default();
        for (name, directory) in [
            ("app_host_kernel", "crates/kernel/src"),
            ("mcp_adapter", "crates/mcp-adapter/src"),
            ("host_lib", "host/src-tauri/src"),
        ] {
            source.directory(&repository.join(directory), &[name.to_string()]);
        }
        source
    }

    fn directory(&mut self, directory: &Path, module: &[String]) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap().to_string();
            if matches!(name.as_str(), "tests" | "test_app" | "bin" | "main") {
                continue;
            }
            let mut inner = module.to_vec();
            if !matches!(name.as_str(), "lib" | "mod") {
                inner.push(name);
            }
            if path.is_dir() {
                self.directory(&path, &inner);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                self.items(syn::parse_file(&text).unwrap().items, &inner);
            }
        }
    }

    fn items(&mut self, items: Vec<Item>, module: &[String]) {
        for item in items {
            let name = match &item {
                Item::Struct(item) => item.ident.to_string(),
                Item::Enum(item) => item.ident.to_string(),
                Item::Type(item) => item.ident.to_string(),
                Item::Use(item) => {
                    let imports = self.imports.entry(module.to_vec()).or_default();
                    collect_imports(&item.tree, &mut Vec::new(), imports);
                    continue;
                }
                Item::Mod(item) => {
                    if let Some((_, items)) = &item.content {
                        let mut inner = module.to_vec();
                        inner.push(item.ident.to_string());
                        self.items(items.clone(), &inner);
                    }
                    continue;
                }
                Item::Fn(item) if module == self.host_root() => {
                    self.functions
                        .insert(item.sig.ident.to_string(), item.sig.clone());
                    continue;
                }
                // `ids.rs` declares its transparent string newtypes by macro.
                Item::Macro(item) if item.mac.path.is_ident("id_type") => {
                    let name = item.mac.tokens.to_string();
                    let item = syn::parse_str(&format!("type {name} = String;")).unwrap();
                    self.define(name, module, item);
                    continue;
                }
                _ => continue,
            };
            self.define(name, module, item);
        }
    }

    fn define(&mut self, name: String, module: &[String], item: Item) {
        self.definitions.entry(name).or_default().push(Definition {
            module: module.to_vec(),
            item,
        });
    }

    /// The definition `path` names inside `module`.
    fn resolve(&self, path: &syn::Path, module: &[String]) -> &Definition {
        let mut segments: Vec<String> = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        if let Some(import) = self
            .imports
            .get(module)
            .and_then(|imports| imports.get(&segments[0]))
        {
            segments.splice(..1, import.iter().cloned());
        }
        let name = segments.pop().unwrap();
        let candidates = self
            .definitions
            .get(&name)
            .unwrap_or_else(|| panic!("unknown wire type {name} in {}", module.join("::")));
        if let [only] = candidates.as_slice() {
            return only;
        }
        // Several modules declare this name. An unqualified one is local;
        // otherwise the last path segment names the module or crate.
        candidates
            .iter()
            .find(|candidate| match segments.last().map(String::as_str) {
                None | Some("self") => candidate.module == module,
                Some("super") => candidate.module == module[..module.len() - 1],
                Some("crate") => candidate.module == module[..1],
                Some(parent) => candidate.module.last().is_some_and(|last| last == parent),
            })
            .unwrap_or_else(|| panic!("ambiguous wire type {name} in {}", module.join("::")))
    }
}

fn collect_imports(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    imports: &mut BTreeMap<String, Vec<String>>,
) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_imports(&path.tree, prefix, imports);
            prefix.pop();
        }
        UseTree::Name(name) => {
            let mut path = prefix.clone();
            // `use a::b::{self}` imports `b`.
            if name.ident != "self" {
                path.push(name.ident.to_string());
            }
            if let Some(name) = path.last().cloned() {
                imports.insert(name, path);
            }
        }
        UseTree::Rename(rename) => {
            let mut path = prefix.clone();
            path.push(rename.ident.to_string());
            imports.insert(rename.rename.to_string(), path);
        }
        UseTree::Group(group) => {
            for tree in &group.items {
                collect_imports(tree, prefix, imports);
            }
        }
        UseTree::Glob(_) => {}
    }
}

struct Contract<'a> {
    source: &'a Source,
    /// Every type reached so far, by name, with the directions it travels.
    uses: BTreeMap<String, (&'a Definition, Uses)>,
    pending: Vec<String>,
}

impl<'a> Contract<'a> {
    fn new(source: &'a Source) -> Self {
        Self {
            source,
            uses: BTreeMap::new(),
            pending: Vec::new(),
        }
    }

    fn command(&mut self, out: &mut String, command: &str, refreshes: &[&str]) {
        let root = self.source.host_root();
        let signature = self
            .source
            .functions
            .get(command)
            .unwrap_or_else(|| panic!("missing command function: {command}"));
        let mut arguments = Vec::new();
        let mut progress = None;
        for argument in &signature.inputs {
            let FnArg::Typed(argument) = argument else {
                panic!("unexpected receiver in {command}")
            };
            let Pat::Ident(name) = argument.pat.as_ref() else {
                panic!("unexpected argument pattern in {command}")
            };
            let ty = argument.ty.as_ref();
            match last_segment(ty).map(|segment| segment.ident.to_string()) {
                // Tauri injects these; the caller never sends them.
                Some(name) if matches!(name.as_str(), "HostState" | "AppHandle") => {}
                Some(name) if name == "Channel" => {
                    let [event] = type_arguments(ty)[..] else {
                        panic!("untyped progress channel in {command}")
                    };
                    progress = Some(self.ty(event, &root, Direction::Written, &[]));
                }
                _ => {
                    let optional = if is_option(ty) { "?" } else { "" };
                    arguments.push(format!(
                        "{}{optional}: {}",
                        name.ident.to_string().to_lower_camel_case(),
                        self.ty(ty, &root, Direction::Read, &[])
                    ));
                }
            }
        }
        let result = match &signature.output {
            ReturnType::Default => "void".into(),
            ReturnType::Type(_, ty) => {
                let ok = match (last_segment(ty), type_arguments(ty).as_slice()) {
                    (Some(segment), [ok, error]) if segment.ident == "Result" => {
                        self.ty(error, &root, Direction::Written, &[]);
                        *ok
                    }
                    _ => ty.as_ref(),
                };
                match ok {
                    Type::Tuple(tuple) if tuple.elems.is_empty() => "void".into(),
                    ok => self.ty(ok, &root, Direction::Written, &[]),
                }
            }
        };
        writeln!(out, "  {command}: {{").unwrap();
        writeln!(out, "    args: {};", object(&arguments)).unwrap();
        writeln!(out, "    result: {result};").unwrap();
        if let Some(progress) = progress {
            writeln!(out, "    progress: {progress};").unwrap();
        }
        if !refreshes.is_empty() {
            let scopes: Vec<_> = refreshes.iter().map(|scope| format!("{scope:?}")).collect();
            writeln!(out, "    refreshes: [{}];", scopes.join(", ")).unwrap();
        }
        writeln!(out, "  }};").unwrap();
    }

    /// Render every reached type. Rendering one can reach another, or reach a
    /// known one from the other direction, so repeat until nothing changes.
    fn reachable_types(&mut self) -> Vec<String> {
        while let Some(name) = self.pending.pop() {
            let (definition, uses) = self.uses[&name];
            self.definition(definition, uses);
        }
        let types: Vec<_> = self.uses.values().copied().collect();
        types
            .into_iter()
            .map(|(definition, uses)| self.definition(definition, uses))
            .collect()
    }

    fn ty(
        &mut self,
        ty: &Type,
        module: &[String],
        direction: Direction,
        generics: &[String],
    ) -> String {
        let path = match ty {
            Type::Reference(reference) => {
                return self.ty(&reference.elem, module, direction, generics)
            }
            Type::Paren(paren) => return self.ty(&paren.elem, module, direction, generics),
            Type::Slice(slice) => {
                return array(self.ty(&slice.elem, module, direction, generics));
            }
            Type::Tuple(tuple) if tuple.elems.is_empty() => return "null".into(),
            Type::Tuple(tuple) => {
                let elements: Vec<_> = tuple
                    .elems
                    .iter()
                    .map(|element| self.ty(element, module, direction, generics))
                    .collect();
                return format!("[{}]", elements.join(", "));
            }
            Type::Path(path) => &path.path,
            _ => panic!("unsupported wire type in {}", module.join("::")),
        };
        let name = path.segments.last().unwrap().ident.to_string();
        if name == "DateTime" || name == "NaiveDate" {
            return "string".into();
        }
        let arguments: Vec<String> = type_arguments(ty)
            .into_iter()
            .map(|argument| self.ty(argument, module, direction, generics))
            .collect();
        match (name.as_str(), arguments.as_slice()) {
            (name, []) if generics.iter().any(|generic| generic == name) => name.into(),
            ("String" | "str" | "char" | "PathBuf" | "Uuid", []) => "string".into(),
            ("bool", []) => "boolean".into(),
            (
                "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "isize"
                | "f32" | "f64" | "NonZeroU32",
                [],
            ) => "number".into(),
            ("Value", []) => "JsonValue".into(),
            ("JsonObject", []) => "JsonObject".into(),
            ("Map", [key, value]) if key == "string" && value == "JsonValue" => "JsonObject".into(),
            ("Option", [inner]) => format!("{inner} | null"),
            ("Box" | "Arc" | "Cow", [inner]) => inner.clone(),
            ("Vec" | "VecDeque" | "BTreeSet" | "HashSet", [inner]) => array(inner.clone()),
            ("BTreeMap" | "HashMap", [_, value]) => format!("Record<string, {value}>"),
            _ => {
                let definition = self.source.resolve(path, module);
                // Newtype IDs and plain aliases read better as their target.
                if let Item::Type(alias) = &definition.item {
                    return self.ty(&alias.ty, &definition.module, direction, &[]);
                }
                self.reach(&name, definition, direction);
                if arguments.is_empty() {
                    name
                } else {
                    format!("{name}<{}>", arguments.join(", "))
                }
            }
        }
    }

    fn reach(&mut self, name: &str, definition: &'a Definition, direction: Direction) {
        let (known, uses) = self
            .uses
            .entry(name.into())
            .or_insert((definition, Uses::default()));
        assert!(
            std::ptr::eq(*known, definition),
            "two wire types are named {name}; rename one"
        );
        let seen = match direction {
            Direction::Read => &mut uses.read,
            Direction::Written => &mut uses.written,
        };
        if !std::mem::replace(seen, true) {
            self.pending.push(name.into());
        }
    }

    fn definition(&mut self, definition: &'a Definition, uses: Uses) -> String {
        let input = derive_input(&definition.item);
        with_container(&input, |container| {
            let name = container.ident.to_string();
            let generics: Vec<String> = container
                .generics
                .type_params()
                .map(|parameter| parameter.ident.to_string())
                .collect();
            let parameters = if generics.is_empty() {
                String::new()
            } else {
                format!("<{}>", generics.join(", "))
            };
            let context = Shape {
                name: &name,
                module: &definition.module,
                uses,
                generics: &generics,
                defaulted: !container.attrs.default().is_none(),
            };
            context.check_derives(&input, container);
            match &container.data {
                Data::Struct(Style::Struct, fields) if !container.attrs.transparent() => {
                    let fields = self.fields(fields, &context);
                    let mut text = format!("export interface {name}{parameters} {{\n");
                    for field in fields {
                        writeln!(text, "  {field};").unwrap();
                    }
                    text + "}\n"
                }
                Data::Struct(Style::Newtype, fields) => {
                    let ty = self.context_type(fields[0].ty, &context);
                    format!("export type {name}{parameters} = {ty};\n")
                }
                Data::Struct(..) => panic!("unsupported wire struct {name}"),
                Data::Enum(variants) => {
                    let mut text = format!("export type {name}{parameters} =");
                    for variant in variants {
                        write!(text, "\n  | {}", self.variant(container, variant, &context))
                            .unwrap();
                    }
                    text + ";\n"
                }
            }
        })
    }

    fn variant(
        &mut self,
        container: &Container,
        variant: &serde_derive_internals::ast::Variant,
        context: &Shape,
    ) -> String {
        let name = context.wire_name(variant.attrs.name());
        assert!(
            !variant.attrs.skip_serializing()
                && !variant.attrs.skip_deserializing()
                && !variant.attrs.untagged()
                && !variant.attrs.other(),
            "unsupported variant attribute on {}::{name}",
            context.name
        );
        let content = match variant.style {
            Style::Unit => None,
            Style::Newtype => Some(self.context_type(variant.fields[0].ty, context)),
            Style::Struct => Some(object(&self.fields(&variant.fields, context))),
            Style::Tuple => panic!("unsupported tuple variant {}::{name}", context.name),
        };
        match (container.attrs.tag(), content) {
            (TagType::External, None) => format!("{name:?}"),
            (TagType::External, Some(content)) => format!("{{ {}: {content} }}", key(&name)),
            (TagType::Internal { tag }, _) => {
                let mut fields = vec![format!("{tag}: {name:?}")];
                match variant.style {
                    Style::Unit => {}
                    Style::Newtype => {
                        fields.extend(self.inlined_fields(variant.fields[0].ty, context))
                    }
                    _ => fields.extend(self.fields(&variant.fields, context)),
                }
                object(&fields)
            }
            (TagType::Adjacent { tag, .. }, None) => object(&[format!("{tag}: {name:?}")]),
            (TagType::Adjacent { tag, content: key }, Some(content)) => {
                object(&[format!("{tag}: {name:?}"), format!("{key}: {content}")])
            }
            (TagType::None, None) => "null".into(),
            (TagType::None, Some(content)) => content,
        }
    }

    fn fields(&mut self, fields: &[Field], context: &Shape) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for field in fields {
            if field.attrs.flatten() {
                out.extend(self.inlined_fields(field.ty, context));
                continue;
            }
            let Uses { read, written } = context.uses;
            let name = context.wire_name(field.attrs.name());
            let label = format!("{}.{name}", context.name);
            // The one shared codec: `null` is allowed, leaving the key out is not.
            let required_option = field.attrs.deserialize_with().is_some_and(|codec| {
                let name = &codec.path.segments.last().unwrap().ident;
                name == "deserialize_required_option"
            });
            assert!(
                field.attrs.serialize_with().is_none()
                    && (required_option || field.attrs.deserialize_with().is_none()),
                "{label} has a custom codec, so its wire type cannot be read from its Rust type"
            );
            if field.attrs.skip_serializing() && field.attrs.skip_deserializing() {
                continue;
            }
            assert!(
                !(written && field.attrs.skip_serializing()
                    || read && field.attrs.skip_deserializing()),
                "{label} is skipped in one direction only"
            );
            let omitted = written && field.attrs.skip_serializing_if().is_some();
            let defaulted = context.defaulted
                || !field.attrs.default().is_none()
                || (is_option(field.ty) && !required_option);
            assert!(
                !(read && omitted) || defaulted,
                "{label} can be left out by the host but not by a caller"
            );
            // A type the host also writes keeps the written shape: always
            // sending a field is valid even where a caller may omit it.
            let optional = if written { omitted } else { defaulted };
            let mut ty = self.context_type(field.ty, context);
            if omitted && !read {
                // Skipping `None` means the host never writes `null` here.
                ty = ty.trim_end_matches(" | null").into();
            }
            out.push(format!(
                "{}{}: {ty}",
                key(&name),
                if optional { "?" } else { "" }
            ));
        }
        let mut names = BTreeSet::new();
        for field in &out {
            let name = field.split([':', '?']).next().unwrap();
            assert!(names.insert(name), "{} writes {name} twice", context.name);
        }
        out
    }

    /// The fields of a struct that serde merges into its parent object.
    fn inlined_fields(&mut self, ty: &Type, context: &Shape) -> Vec<String> {
        let Type::Path(path) = ty else {
            panic!("unsupported flattened type in {}", context.name)
        };
        let definition = self.source.resolve(&path.path, context.module);
        let input = derive_input(&definition.item);
        with_container(&input, |container| {
            let Data::Struct(Style::Struct, fields) = &container.data else {
                panic!("{} flattens something other than a struct", context.name)
            };
            assert!(container.generics.params.is_empty());
            self.fields(
                fields,
                &Shape {
                    name: &container.ident.to_string(),
                    module: &definition.module,
                    defaulted: !container.attrs.default().is_none(),
                    ..*context
                },
            )
        })
    }

    fn context_type(&mut self, ty: &Type, context: &Shape) -> String {
        let mut text = String::new();
        for (used, direction) in [
            (context.uses.read, Direction::Read),
            (context.uses.written, Direction::Written),
        ] {
            if used {
                text = self.ty(ty, context.module, direction, context.generics);
            }
        }
        text
    }
}

/// What rendering a type's fields needs to know about the type.
#[derive(Clone, Copy)]
struct Shape<'a> {
    name: &'a str,
    module: &'a [String],
    uses: Uses,
    generics: &'a [String],
    defaulted: bool,
}

impl Shape<'_> {
    fn wire_name(&self, name: &serde_derive_internals::attr::Name) -> String {
        let (written, read) = (name.serialize_name(), name.deserialize_name());
        assert!(
            written == read || !(self.uses.read && self.uses.written),
            "{} names {written} differently in each direction",
            self.name
        );
        if self.uses.written { written } else { read }.to_string()
    }

    /// A hand-written impl says nothing about its shape here. The one exception
    /// is a stricter `Deserialize` beside a derived `Serialize`.
    fn check_derives(&self, input: &syn::DeriveInput, container: &Container) {
        let mut derives = BTreeSet::new();
        for attribute in &input.attrs {
            if attribute.path().is_ident("derive") {
                let _ = attribute.parse_nested_meta(|meta| {
                    derives.insert(meta.path.segments.last().unwrap().ident.to_string());
                    Ok(())
                });
            }
        }
        assert!(
            derives.contains("Serialize")
                || (!self.uses.written && derives.contains("Deserialize")),
            "{} is on the wire without a serde derive",
            self.name
        );
        assert!(
            container.attrs.type_into().is_none()
                && container.attrs.type_from().is_none()
                && container.attrs.remote().is_none(),
            "{} converts to another type on the wire",
            self.name
        );
    }
}

fn derive_input(item: &Item) -> syn::DeriveInput {
    match item {
        Item::Struct(item) => item.clone().into(),
        Item::Enum(item) => item.clone().into(),
        _ => unreachable!("only structs and enums become named wire types"),
    }
}

fn with_container<T>(input: &syn::DeriveInput, render: impl FnOnce(&Container) -> T) -> T {
    let errors = Ctxt::new();
    let container = Container::from_ast(&errors, input, Derive::Serialize);
    errors.check().unwrap();
    render(&container.unwrap())
}

fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) => path.path.segments.last(),
        _ => None,
    }
}

fn type_arguments(ty: &Type) -> Vec<&Type> {
    let Some(PathArguments::AngleBracketed(arguments)) =
        last_segment(ty).map(|segment| &segment.arguments)
    else {
        return Vec::new();
    };
    arguments
        .args
        .iter()
        .filter_map(|argument| match argument {
            GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })
        .collect()
}

fn is_option(ty: &Type) -> bool {
    last_segment(ty).is_some_and(|segment| segment.ident == "Option")
}

fn array(element: String) -> String {
    if element.contains(' ') {
        format!("({element})[]")
    } else {
        format!("{element}[]")
    }
}

/// A property name, quoted when TypeScript requires it.
fn key(name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        name.into()
    } else {
        format!("{name:?}")
    }
}

fn object(fields: &[String]) -> String {
    if fields.is_empty() {
        "{}".into()
    } else {
        format!("{{ {} }}", fields.join("; "))
    }
}

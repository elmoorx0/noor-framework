// ============================================================
// GraphQL Support - دعم GraphQL
// ============================================================
// Simple GraphQL-like query resolver for Noor applications.
// Supports queries, mutations, and schema definition.
//
// دعم GraphQL بسيط لتطبيقات نور.
// ============================================================

use std::collections::HashMap;
use std::sync::Arc;
use parking_lot::RwLock;
use serde::{Serialize, Deserialize};

/// GraphQL field type
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GraphQLType {
    String,
    Int,
    Float,
    Boolean,
    ID,
    Custom(String),
    List(Box<GraphQLType>),
    Nullable(Box<GraphQLType>),
}

impl GraphQLType {
    pub fn to_str(&self) -> String {
        match self {
            Self::String => "String".to_string(),
            Self::Int => "Int".to_string(),
            Self::Float => "Float".to_string(),
            Self::Boolean => "Boolean".to_string(),
            Self::ID => "ID".to_string(),
            Self::Custom(name) => name.clone(),
            Self::List(inner) => format!("[{}]", inner.to_str()),
            Self::Nullable(inner) => inner.to_str(),
        }
    }
}

/// GraphQL field definition
#[derive(Debug, Clone)]
pub struct GraphQLField {
    pub name: String,
    pub field_type: GraphQLType,
    pub description: Option<String>,
    pub arguments: Vec<GraphQLArgument>,
}

/// GraphQL argument definition
#[derive(Debug, Clone)]
pub struct GraphQLArgument {
    pub name: String,
    pub arg_type: GraphQLType,
    pub default_value: Option<serde_json::Value>,
    pub required: bool,
}

/// GraphQL type definition
#[derive(Debug, Clone)]
pub struct GraphQLType_ {
    pub name: String,
    pub fields: Vec<GraphQLField>,
    pub description: Option<String>,
}

/// GraphQL schema
#[derive(Debug, Clone)]
pub struct GraphQLSchema {
    pub query_type: Option<GraphQLType_>,
    pub mutation_type: Option<GraphQLType_>,
    pub types: Vec<GraphQLType_>,
}

/// Resolver function type
type ResolverFn = Arc<dyn Fn(&HashMap<String, serde_json::Value>) -> crate::NoorResult<serde_json::Value> + Send + Sync>;

/// GraphQL resolver registry
pub struct GraphQLResolver {
    resolvers: Arc<RwLock<HashMap<String, ResolverFn>>>,
    schema: Arc<RwLock<GraphQLSchema>>,
}

impl Default for GraphQLResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphQLResolver {
    pub fn new() -> Self {
        Self {
            resolvers: Arc::new(RwLock::new(HashMap::new())),
            schema: Arc::new(RwLock::new(GraphQLSchema {
                query_type: None,
                mutation_type: None,
                types: vec![],
            })),
        }
    }
    
    /// Register a resolver for a field
    pub fn resolver<F>(&self, field_name: &str, resolver: F) -> &Self
    where
        F: Fn(&HashMap<String, serde_json::Value>) -> crate::NoorResult<serde_json::Value> + Send + Sync + 'static,
    {
        self.resolvers
            .write()
            .insert(field_name.to_string(), Arc::new(resolver));
        self
    }
    
    /// Set the schema
    pub fn set_schema(&self, schema: GraphQLSchema) {
        *self.schema.write() = schema;
    }
    
    /// Execute a query.
    ///
    /// the parser now handles arguments, aliases, and nested
    /// selections. Sub-field names are passed to resolvers via a
    /// special `"__fields"` key in the arguments map (a JSON array
    /// of requested sub-field names), so resolvers can optionally
    /// prune their output to only the requested fields.
    pub fn execute(&self, query: &str, _variables: HashMap<String, serde_json::Value>) -> crate::NoorResult<GraphQLResponse> {
        let parsed = Self::parse_query(query)?;

        let mut data = serde_json::Map::new();
        let mut errors = Vec::new();

        for field in &parsed.fields {
            if let Some(resolver) = self.resolvers.read().get(&field.name) {
                // Build the arguments map, injecting sub-field names
                // under `"__fields"` so resolvers can optionally prune.
                let mut args = field.arguments.clone();
                if !field.sub_fields.is_empty() {
                    let sub_names: Vec<serde_json::Value> = field.sub_fields.iter()
                        .map(|sf| serde_json::json!(sf.name))
                        .collect();
                    args.insert("__fields".to_string(), serde_json::Value::Array(sub_names));
                }

                match resolver(&args) {
                    Ok(value) => {
                        // Use the alias (if any) as the response key.
                        let key = field.alias.as_ref()
                            .unwrap_or(&field.name)
                            .clone();
                        data.insert(key, value);
                    }
                    Err(e) => {
                        errors.push(GraphQLError {
                            message: e.to_string(),
                            locations: None,
                            path: Some(vec![field.name.clone()]),
                        });
                    }
                }
            } else {
                errors.push(GraphQLError {
                    message: format!("Cannot query field '{}' on type 'Query'", field.name),
                    locations: None,
                    path: Some(vec![field.name.clone()]),
                });
            }
        }

        Ok(GraphQLResponse {
            data: if data.is_empty() { None } else { Some(serde_json::Value::Object(data)) },
            errors: if errors.is_empty() { None } else { Some(errors) },
        })
    }

    /// Parse a GraphQL query.
    ///
    /// rewritten as a proper recursive descent parser that
    /// handles:
    ///   - Operation type (`query`, `mutation`, `subscription`)
    ///   - Aliases (`myField: field`)
    ///   - Arguments (`field(id: "123", count: 42)`)
    ///   - Nested selection sets (`user { name posts { title } }`)
    ///   - String, integer, float, boolean, and null argument values
    ///   - Variable references (`$variable`)
    ///
    /// Does NOT handle (deferred to a future `async-graphql` integration):
    ///   - Fragments (`...FragmentName`, `... on Type`)
    ///   - Directives (`@skip(if: $x)`)
    ///   - Enum values as arguments (treated as strings)
    ///   - List/object argument values (treated as raw JSON)
    fn parse_query(query: &str) -> crate::NoorResult<ParsedQuery> {
        let tokens = tokenize(query);
        let mut parser = Parser { tokens, pos: 0 };

        // Parse optional operation type.
        let operation_type = if parser.peek_is_keyword("query") {
            parser.advance();
            OperationType::Query
        } else if parser.peek_is_keyword("mutation") {
            parser.advance();
            OperationType::Mutation
        } else if parser.peek_is_keyword("subscription") {
            parser.advance();
            OperationType::Subscription
        } else {
            OperationType::Query
        };

        // Skip optional operation name (e.g. `query MyQuery { ... }`).
        if let Token::Name(_) = parser.peek() {
            // If the next token is `{`, this name was the operation name.
            // If the next token is `(`, it's a variable definition — skip it.
            // Either way, advance past the name.
            if !parser.peek_is_brace_open() {
                parser.advance(); // skip operation name
                // Skip variable definitions: ($var: Type!)
                if parser.peek_is_paren_open() {
                    parser.skip_balanced('(', ')');
                }
            }
        }

        // Parse the top-level selection set.
        let fields = parser.parse_selection_set()?;

        Ok(ParsedQuery {
            operation_type,
            fields,
        })
    }
    
    /// Generate schema in SDL (Schema Definition Language)
    pub fn to_sdl(&self) -> String {
        let schema = self.schema.read();
        let mut sdl = String::new();
        
        if let Some(ref query_type) = schema.query_type {
            sdl.push_str(&format!("type {} {{\n", query_type.name));
            for field in &query_type.fields {
                sdl.push_str(&format!("  {}", field.name));
                
                if !field.arguments.is_empty() {
                    sdl.push('(');
                    let args: Vec<String> = field.arguments.iter().map(|arg| {
                        let required = if arg.required { "!" } else { "" };
                        format!("{}: {}{}", arg.name, arg.arg_type.to_str(), required)
                    }).collect();
                    sdl.push_str(&args.join(", "));
                    sdl.push(')');
                }
                
                sdl.push_str(&format!(": {}\n", field.field_type.to_str()));
            }
            sdl.push_str("}\n");
        }
        
        for type_def in &schema.types {
            sdl.push_str(&format!("\ntype {} {{\n", type_def.name));
            for field in &type_def.fields {
                sdl.push_str(&format!("  {}: {}\n", field.name, field.field_type.to_str()));
            }
            sdl.push_str("}\n");
        }
        
        sdl
    }
}

// ============================================================
// Tokenizer + Recursive Descent Parser
// ============================================================

/// A single token produced by the GraphQL tokenizer.
#[derive(Debug, Clone)]
enum Token {
    /// An identifier or keyword: `query`, `user`, `name`, etc.
    Name(String),
    /// A quoted string literal: `"hello"`.
    String(String),
    /// An integer literal: `42`.
    Int(i64),
    /// A float literal: `3.14`.
    Float(f64),
    /// Punctuation: `{`, `}`, `(`, `)`, `:`, `,`, `!`, `[`, `]`, `=`, `@`, `$`, `...`.
    Punct(&'static str),
    /// A variable reference: `$userId`.
    Variable(String),
    /// End of input.
    Eof,
}

/// Convert a raw GraphQL query string into a flat list of tokens.
///
/// This is a simple character-level scanner — no regex, no lookhead
/// beyond a single character. It handles:
///   - Names (identifiers starting with a letter or `_`)
///   - String literals (double-quoted, with basic `\"` escaping)
///   - Numbers (integers and floats, including a leading `-`)
///   - Variables (`$name`)
///   - Punctuation (`{}()!:,[]=@$...`)
///   - Comments (`# ...` to end of line, skipped)
fn tokenize(input: &str) -> Vec<Token> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        // Skip whitespace.
        if c.is_whitespace() {
            i += 1;
            continue;
        }

        // Skip comments (# to end of line).
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        // Punctuation (single char).
        match c {
            '{' => { tokens.push(Token::Punct("{")); i += 1; continue; }
            '}' => { tokens.push(Token::Punct("}")); i += 1; continue; }
            '(' => { tokens.push(Token::Punct("(")); i += 1; continue; }
            ')' => { tokens.push(Token::Punct(")")); i += 1; continue; }
            ':' => { tokens.push(Token::Punct(":")); i += 1; continue; }
            ',' => { tokens.push(Token::Punct(",")); i += 1; continue; }
            '!' => { tokens.push(Token::Punct("!")); i += 1; continue; }
            '[' => { tokens.push(Token::Punct("[")); i += 1; continue; }
            ']' => { tokens.push(Token::Punct("]")); i += 1; continue; }
            '=' => { tokens.push(Token::Punct("=")); i += 1; continue; }
            '@' => { tokens.push(Token::Punct("@")); i += 1; continue; }
            _ => {}
        }

        // Spread operator `...`.
        if c == '.' && i + 2 < chars.len() && chars[i + 1] == '.' && chars[i + 2] == '.' {
            tokens.push(Token::Punct("..."));
            i += 3;
            continue;
        }

        // Variable: `$name`.
        if c == '$' {
            i += 1;
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let name = chars[start..i].iter().collect();
            tokens.push(Token::Variable(name));
            continue;
        }

        // String literal: `"..."`.
        if c == '"' {
            i += 1; // skip opening quote
            let mut s = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    // Basic escape handling.
                    match chars[i + 1] {
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        '/' => s.push('/'),
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        other => {
                            s.push('\\');
                            s.push(other);
                        }
                    }
                    i += 2;
                } else {
                    s.push(chars[i]);
                    i += 1;
                }
            }
            i += 1; // skip closing quote
            tokens.push(Token::String(s));
            continue;
        }

        // Number: integer or float (optionally negative).
        if c.is_ascii_digit() || (c == '-' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()) {
            let start = i;
            if c == '-' { i += 1; }
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let is_float = i < chars.len() && chars[i] == '.';
            if is_float {
                i += 1; // skip dot
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                let val: f64 = s.parse().unwrap_or(0.0);
                tokens.push(Token::Float(val));
            } else {
                let s: String = chars[start..i].iter().collect();
                let val: i64 = s.parse().unwrap_or(0);
                tokens.push(Token::Int(val));
            }
            continue;
        }

        // Name (identifier or keyword).
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            tokens.push(Token::Name(name));
            continue;
        }

        // Unknown character — skip it (the parser will handle the
        // resulting token stream gracefully).
        i += 1;
    }

    tokens.push(Token::Eof);
    tokens
}

/// A recursive descent parser over a flat `Vec<Token>`.
struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Token {
        self.tokens.get(self.pos).cloned().unwrap_or(Token::Eof)
    }

    fn peek_at(&self, offset: usize) -> Token {
        self.tokens.get(self.pos + offset).cloned().unwrap_or(Token::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek();
        self.pos += 1;
        tok
    }

    fn peek_is_keyword(&self, kw: &str) -> bool {
        matches!(self.peek(), Token::Name(ref n) if n == kw)
    }

    fn peek_is_brace_open(&self) -> bool {
        matches!(self.peek(), Token::Punct("{"))
    }

    fn peek_is_paren_open(&self) -> bool {
        matches!(self.peek(), Token::Punct("("))
    }

    /// Skip a balanced group delimited by `open` and `close`
    /// (e.g. `(` … `)`). Used to skip variable definitions.
    fn skip_balanced(&mut self, open: char, close: char) {
        let open_str: &str = match open { '(' => "(", '{' => "{", '[' => "[", _ => return };
        let close_str: &str = match close { ')' => ")", '}' => "}", ']' => "]", _ => return };

        if !matches!(self.peek(), Token::Punct(p) if p == open_str) {
            return;
        }
        let mut depth = 0;
        while self.pos < self.tokens.len() {
            match &self.tokens[self.pos] {
                Token::Punct(p) if *p == open_str => depth += 1,
                Token::Punct(p) if *p == close_str => {
                    depth -= 1;
                    self.pos += 1;
                    if depth == 0 { return; }
                    continue;
                }
                Token::Eof => return,
                _ => {}
            }
            self.pos += 1;
        }
    }

    /// Parse a selection set: `{ field field ... }`.
    fn parse_selection_set(&mut self) -> crate::NoorResult<Vec<ParsedField>> {
        // Expect `{`.
        if !matches!(self.peek(), Token::Punct("{")) {
            return Err(crate::NoorError::Internal(
                format!("GraphQL parse error: expected `{{` but got `{:?}`", self.peek())
            ));
        }
        self.advance(); // consume `{`

        let mut fields = Vec::new();
        loop {
            match self.peek() {
                Token::Punct("}") => {
                    self.advance(); // consume `}`
                    break;
                }
                Token::Eof => {
                    return Err(crate::NoorError::Internal(
                        "GraphQL parse error: unexpected end of input in selection set".to_string()
                    ));
                }
                _ => {
                    let field = self.parse_field()?;
                    fields.push(field);
                }
            }
        }
        Ok(fields)
    }

    /// Parse a single field:
    ///   `alias?: name arguments? selectionSet?`
    fn parse_field(&mut self) -> crate::NoorResult<ParsedField> {
        // The first token is either a name (the field name) or an
        // alias (name followed by `:`).
        let first_name = match self.advance() {
            Token::Name(n) => n,
            other => return Err(crate::NoorError::Internal(
                format!("GraphQL parse error: expected field name but got `{:?}`", other)
            )),
        };

        // Check for alias: `alias: realName`.
        let (alias, name) = if matches!(self.peek(), Token::Punct(":")) {
            self.advance(); // consume `:`
            let real_name = match self.advance() {
                Token::Name(n) => n,
                other => return Err(crate::NoorError::Internal(
                    format!("GraphQL parse error: expected field name after alias but got `{:?}`", other)
                )),
            };
            (Some(first_name), real_name)
        } else {
            (None, first_name)
        };

        // Parse optional arguments: `(key: value, ...)`.
        let arguments = if matches!(self.peek(), Token::Punct("(")) {
            self.parse_arguments()?
        } else {
            HashMap::new()
        };

        // Parse optional nested selection set: `{ ... }`.
        let sub_fields = if matches!(self.peek(), Token::Punct("{")) {
            self.parse_selection_set()?
        } else {
            Vec::new()
        };

        // Skip optional trailing comma (GraphQL allows `field,` in
        // selection sets for readability).
        if matches!(self.peek(), Token::Punct(",")) {
            self.advance();
        }

        Ok(ParsedField {
            name,
            alias,
            arguments,
            sub_fields,
        })
    }

    /// Parse arguments: `(key: value, key: value, ...)`.
    fn parse_arguments(&mut self) -> crate::NoorResult<HashMap<String, serde_json::Value>> {
        // Expect `(`.
        self.advance(); // consume `(`

        let mut args = HashMap::new();
        loop {
            match self.peek() {
                Token::Punct(")") => {
                    self.advance(); // consume `)`
                    break;
                }
                Token::Eof => {
                    return Err(crate::NoorError::Internal(
                        "GraphQL parse error: unexpected end of input in arguments".to_string()
                    ));
                }
                _ => {
                    // Parse `key: value`.
                    let key = match self.advance() {
                        Token::Name(n) => n,
                        other => return Err(crate::NoorError::Internal(
                            format!("GraphQL parse error: expected argument name but got `{:?}`", other)
                        )),
                    };

                    // Expect `:`.
                    if !matches!(self.peek(), Token::Punct(":")) {
                        return Err(crate::NoorError::Internal(
                            format!("GraphQL parse error: expected `:` after argument name but got `{:?}`", self.peek())
                        ));
                    }
                    self.advance(); // consume `:`

                    // Parse value.
                    let value = self.parse_value()?;
                    args.insert(key, value);

                    // Optional comma.
                    if matches!(self.peek(), Token::Punct(",")) {
                        self.advance();
                    }
                }
            }
        }
        Ok(args)
    }

    /// Parse a single value: string, int, float, boolean, null,
    /// variable, or enum (treated as string).
    fn parse_value(&mut self) -> crate::NoorResult<serde_json::Value> {
        match self.advance() {
            Token::String(s) => Ok(serde_json::Value::String(s)),
            Token::Int(n) => Ok(serde_json::json!(n)),
            Token::Float(f) => Ok(serde_json::json!(f)),
            Token::Name(n) => match n.as_str() {
                "true" => Ok(serde_json::Value::Bool(true)),
                "false" => Ok(serde_json::Value::Bool(false)),
                "null" => Ok(serde_json::Value::Null),
                // Enum values are treated as strings.
                _ => Ok(serde_json::Value::String(n)),
            },
            Token::Variable(v) => {
                // Variable reference — we don't resolve variables
                // (the `execute` method ignores `_variables` for now),
                // so we pass the variable name as a string with a `$`
                // prefix so the resolver can identify it.
                Ok(serde_json::Value::String(format!("${}", v)))
            }
            Token::Punct("[") => {
                // List value: [val, val, ...]
                let mut items = Vec::new();
                loop {
                    if matches!(self.peek(), Token::Punct("]")) {
                        self.advance();
                        break;
                    }
                    items.push(self.parse_value()?);
                    if matches!(self.peek(), Token::Punct(",")) {
                        self.advance();
                    }
                }
                Ok(serde_json::Value::Array(items))
            }
            other => Err(crate::NoorError::Internal(
                format!("GraphQL parse error: expected a value but got `{:?}`", other)
            )),
        }
    }
}

/// Parsed GraphQL query
#[derive(Debug)]
struct ParsedQuery {
    operation_type: OperationType,
    fields: Vec<ParsedField>,
}

#[derive(Debug)]
enum OperationType {
    Query,
    Mutation,
    Subscription,
}

/// A single field in a GraphQL selection set.
///
/// now supports aliases (`myField: field`), arguments
/// (`field(id: "123")`), and nested sub-selections
/// (`user { name posts { title } }`).
#[derive(Debug)]
struct ParsedField {
    name: String,
    alias: Option<String>,
    arguments: HashMap<String, serde_json::Value>,
    /// Nested sub-fields (the `{ ... }` selection set after the field
    /// name + optional arguments). Empty for scalar fields.
    sub_fields: Vec<ParsedField>,
}

/// GraphQL response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphQLResponse {
    pub data: Option<serde_json::Value>,
    pub errors: Option<Vec<GraphQLError>>,
}

/// GraphQL error
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphQLError {
    pub message: String,
    pub locations: Option<Vec<SourceLocation>>,
    pub path: Option<Vec<String>>,
}

/// Source location in a query
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceLocation {
    pub line: u32,
    pub column: u32,
}

/// Schema builder for constructing GraphQL schemas
pub struct SchemaBuilder {
    query_type: Option<GraphQLType_>,
    mutation_type: Option<GraphQLType_>,
    types: Vec<GraphQLType_>,
}

impl Default for SchemaBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SchemaBuilder {
    pub fn new() -> Self {
        Self {
            query_type: None,
            mutation_type: None,
            types: vec![],
        }
    }
    
    pub fn query_type(mut self, type_def: GraphQLType_) -> Self {
        self.query_type = Some(type_def);
        self
    }
    
    pub fn mutation_type(mut self, type_def: GraphQLType_) -> Self {
        self.mutation_type = Some(type_def);
        self
    }
    
    pub fn type_def(mut self, type_def: GraphQLType_) -> Self {
        self.types.push(type_def);
        self
    }
    
    pub fn build(self) -> GraphQLSchema {
        GraphQLSchema {
            query_type: self.query_type,
            mutation_type: self.mutation_type,
            types: self.types,
        }
    }
}

/// Field builder helper
pub struct FieldBuilder {
    field: GraphQLField,
}

impl FieldBuilder {
    pub fn new(name: &str, field_type: GraphQLType) -> Self {
        Self {
            field: GraphQLField {
                name: name.to_string(),
                field_type,
                description: None,
                arguments: vec![],
            },
        }
    }
    
    pub fn description(mut self, desc: &str) -> Self {
        self.field.description = Some(desc.to_string());
        self
    }
    
    pub fn argument(mut self, name: &str, arg_type: GraphQLType, required: bool) -> Self {
        self.field.arguments.push(GraphQLArgument {
            name: name.to_string(),
            arg_type,
            default_value: None,
            required,
        });
        self
    }
    
    pub fn build(self) -> GraphQLField {
        self.field
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_graphql_resolver() {
        let resolver = GraphQLResolver::new();
        
        resolver.resolver("hello", |_| {
            Ok(serde_json::json!("Hello, World!"))
        });
        
        let response = resolver.execute("{ hello }", HashMap::new()).unwrap();
        
        assert!(response.data.is_some());
        assert!(response.errors.is_none());
        
        let data = response.data.unwrap();
        assert_eq!(data["hello"], "Hello, World!");
    }
    
    #[test]
    fn test_graphql_missing_field() {
        let resolver = GraphQLResolver::new();
        
        let response = resolver.execute("{ nonexistent }", HashMap::new()).unwrap();
        
        assert!(response.errors.is_some());
        let errors = response.errors.unwrap();
        assert!(errors[0].message.contains("Cannot query field"));
    }
    
    #[test]
    fn test_schema_builder() {
        let schema = SchemaBuilder::new()
            .query_type(GraphQLType_ {
                name: "Query".to_string(),
                fields: vec![
                    FieldBuilder::new("user", GraphQLType::Custom("User".to_string()))
                        .argument("id", GraphQLType::ID, true)
                        .build(),
                    FieldBuilder::new("posts", GraphQLType::List(Box::new(GraphQLType::Custom("Post".to_string()))))
                        .build(),
                ],
                description: None,
            })
            .build();
        
        assert!(schema.query_type.is_some());
        let query = schema.query_type.unwrap();
        assert_eq!(query.fields.len(), 2);
    }
    
    #[test]
    fn test_type_to_str() {
        assert_eq!(GraphQLType::String.to_str(), "String");
        assert_eq!(GraphQLType::Int.to_str(), "Int");
        assert_eq!(
            GraphQLType::List(Box::new(GraphQLType::String)).to_str(),
            "[String]"
        );
    }

    // tests for the recursive descent parser.

    #[test]
    fn test_parse_simple_query() {
        let parsed = GraphQLResolver::parse_query("{ hello }").unwrap();
        assert_eq!(parsed.fields.len(), 1);
        assert_eq!(parsed.fields[0].name, "hello");
        assert!(parsed.fields[0].alias.is_none());
        assert!(parsed.fields[0].arguments.is_empty());
        assert!(parsed.fields[0].sub_fields.is_empty());
    }

    #[test]
    fn test_parse_multiple_fields() {
        let parsed = GraphQLResolver::parse_query("{ hello world foo }").unwrap();
        assert_eq!(parsed.fields.len(), 3);
        assert_eq!(parsed.fields[0].name, "hello");
        assert_eq!(parsed.fields[1].name, "world");
        assert_eq!(parsed.fields[2].name, "foo");
    }

    #[test]
    fn test_parse_with_arguments() {
        let parsed = GraphQLResolver::parse_query(
            r#"{ user(id: "123") }"#
        ).unwrap();
        assert_eq!(parsed.fields.len(), 1);
        assert_eq!(parsed.fields[0].name, "user");
        assert_eq!(parsed.fields[0].arguments.get("id"), Some(&serde_json::json!("123")));
    }

    #[test]
    fn test_parse_with_multiple_arguments() {
        let parsed = GraphQLResolver::parse_query(
            r#"{ posts(limit: 10, offset: 0, published: true) }"#
        ).unwrap();
        let args = &parsed.fields[0].arguments;
        assert_eq!(args.get("limit"), Some(&serde_json::json!(10)));
        assert_eq!(args.get("offset"), Some(&serde_json::json!(0)));
        assert_eq!(args.get("published"), Some(&serde_json::json!(true)));
    }

    #[test]
    fn test_parse_with_alias() {
        let parsed = GraphQLResolver::parse_query(
            r#"{ myUser: user(id: "1") }"#
        ).unwrap();
        assert_eq!(parsed.fields[0].name, "user");
        assert_eq!(parsed.fields[0].alias.as_deref(), Some("myUser"));
    }

    #[test]
    fn test_parse_nested_selection() {
        let parsed = GraphQLResolver::parse_query(
            r#"{ user { name email posts { title } } }"#
        ).unwrap();
        assert_eq!(parsed.fields[0].name, "user");
        assert_eq!(parsed.fields[0].sub_fields.len(), 3);
        assert_eq!(parsed.fields[0].sub_fields[0].name, "name");
        assert_eq!(parsed.fields[0].sub_fields[1].name, "email");
        assert_eq!(parsed.fields[0].sub_fields[2].name, "posts");
        assert_eq!(parsed.fields[0].sub_fields[2].sub_fields.len(), 1);
        assert_eq!(parsed.fields[0].sub_fields[2].sub_fields[0].name, "title");
    }

    #[test]
    fn test_parse_operation_type_query() {
        let parsed = GraphQLResolver::parse_query("query { hello }").unwrap();
        assert!(matches!(parsed.operation_type, OperationType::Query));
    }

    #[test]
    fn test_parse_operation_type_mutation() {
        let parsed = GraphQLResolver::parse_query("mutation { createUser }").unwrap();
        assert!(matches!(parsed.operation_type, OperationType::Mutation));
    }

    #[test]
    fn test_parse_with_named_query() {
        let parsed = GraphQLResolver::parse_query("query MyQuery { hello }").unwrap();
        assert_eq!(parsed.fields.len(), 1);
        assert_eq!(parsed.fields[0].name, "hello");
    }

    #[test]
    fn test_parse_with_comments() {
        let parsed = GraphQLResolver::parse_query(
            "{\n  # This is a comment\n  hello\n}\n"
        ).unwrap();
        assert_eq!(parsed.fields.len(), 1);
        assert_eq!(parsed.fields[0].name, "hello");
    }

    #[test]
    fn test_parse_float_and_null_args() {
        let parsed = GraphQLResolver::parse_query(
            r#"{ stats(ratio: 3.14, missing: null) }"#
        ).unwrap();
        let args = &parsed.fields[0].arguments;
        assert_eq!(args.get("ratio"), Some(&serde_json::json!(3.14)));
        assert_eq!(args.get("missing"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn test_parse_list_argument() {
        let parsed = GraphQLResolver::parse_query(
            r#"{ users(ids: [1, 2, 3]) }"#
        ).unwrap();
        let args = &parsed.fields[0].arguments;
        assert_eq!(
            args.get("ids"),
            Some(&serde_json::json!([1, 2, 3]))
        );
    }

    #[test]
    fn test_execute_with_arguments() {
        let resolver = GraphQLResolver::new();
        resolver.resolver("user", |args| {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            Ok(serde_json::json!({"id": id, "name": "Alice"}))
        });

        let response = resolver.execute(
            r#"{ user(id: "42") }"#,
            HashMap::new(),
        ).unwrap();

        assert!(response.data.is_some());
        let data = response.data.unwrap();
        assert_eq!(data["user"]["id"], "42");
        assert_eq!(data["user"]["name"], "Alice");
    }

    #[test]
    fn test_execute_with_alias() {
        let resolver = GraphQLResolver::new();
        resolver.resolver("user", |_| {
            Ok(serde_json::json!({"name": "Bob"}))
        });

        let response = resolver.execute(
            r#"{ myUser: user { name } }"#,
            HashMap::new(),
        ).unwrap();

        let data = response.data.unwrap();
        // The alias "myUser" should be the response key.
        assert!(data.get("myUser").is_some());
        assert!(data.get("user").is_none());
        assert_eq!(data["myUser"]["name"], "Bob");
    }

    #[test]
    fn test_execute_passes_sub_fields() {
        let resolver = GraphQLResolver::new();
        resolver.resolver("user", |args| {
            // The "__fields" key should contain the requested sub-fields.
            let fields = args.get("__fields");
            assert!(fields.is_some(), "resolvers should receive __fields");
            let fields = fields.unwrap().as_array().unwrap();
            let names: Vec<&str> = fields.iter()
                .filter_map(|v| v.as_str())
                .collect();
            assert!(names.contains(&"name"));
            assert!(names.contains(&"email"));
            Ok(serde_json::json!({"name": "Alice", "email": "alice@example.com"}))
        });

        let response = resolver.execute(
            r#"{ user { name email } }"#,
            HashMap::new(),
        ).unwrap();

        assert!(response.errors.is_none());
    }
}

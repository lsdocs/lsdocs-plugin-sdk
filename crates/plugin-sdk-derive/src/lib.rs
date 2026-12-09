//! `#[derive(Shape)]` for lsdocs-plugin-sdk: implements `Shaped` for a type
//! from its fields, so a collection entry type declares its own shape.
//!
//! Use it through `lsdocs_plugin_sdk::Shape`; the generated code names
//! `::lsdocs_plugin_sdk`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Error, Fields, LitStr, parse_macro_input};

/// Derives `lsdocs_plugin_sdk::shape::Shaped`.
///
/// - A struct with named fields is a `record`. A field whose type is
///   optional (`Option<T>`) or that has `#[serde(default)]` or
///   `skip_serializing_if` is `{"optional": ...}`; `#[serde(skip)]` and
///   `skip_serializing` fields are left out.
/// - A newtype struct (`struct A(T);`) has the shape of `T`.
/// - An enum of unit variants is an `enum` of the variants' names.
///
/// `#[serde(rename = "...")]` and `#[serde(rename_all = "...")]` are
/// honored. Serde attributes that change the encoding in other ways
/// (`flatten`, `tag`, `untagged`, `content`, `transparent`, `with`,
/// `serialize_with`, `deserialize_with`, `remote`) are an error, since
/// the shape would not describe the value.
#[proc_macro_derive(Shape, attributes(serde))]
pub fn derive_shape(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let container = SerdeAttrs::parse(&input.attrs, Target::Container)?;
    let sdk = quote!(::lsdocs_plugin_sdk);
    let shape_ty = quote!(#sdk::protocol::Shape);
    let body = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => {
                let mut fields = Vec::new();
                for field in &named.named {
                    let attrs = SerdeAttrs::parse(&field.attrs, Target::Field)?;
                    if attrs.skip {
                        continue;
                    }
                    let ident = field
                        .ident
                        .as_ref()
                        .ok_or_else(|| Error::new(field.span(), "expected a named field"))?;
                    let name = match attrs.rename {
                        Some(name) => name,
                        None => rename_field(&unraw(ident), container.rename_all),
                    };
                    let ty = &field.ty;
                    let lenient = attrs.default || attrs.skip_if;
                    fields.push(quote! {
                        (
                            ::std::string::String::from(#name),
                            if #lenient || <#ty as #sdk::shape::Shaped>::optional() {
                                #sdk::protocol::Field::Optional {
                                    optional: <#ty as #sdk::shape::Shaped>::shape(),
                                }
                            } else {
                                #sdk::protocol::Field::Required(
                                    <#ty as #sdk::shape::Shaped>::shape(),
                                )
                            },
                        )
                    });
                }
                quote! {
                    #shape_ty::Compound(#sdk::protocol::CompoundShape::Record(
                        ::std::collections::BTreeMap::from([#(#fields),*]),
                    ))
                }
            }
            Fields::Unnamed(unnamed) if unnamed.unnamed.len() == 1 => {
                let field = &unnamed.unnamed[0];
                SerdeAttrs::parse(&field.attrs, Target::Field)?;
                let ty = &field.ty;
                quote!(<#ty as #sdk::shape::Shaped>::shape())
            }
            _ => {
                return Err(Error::new(
                    input.ident.span(),
                    "`Shape` can be derived for structs with named fields, newtype structs and enums of unit variants",
                ));
            }
        },
        Data::Enum(data) => {
            let mut names = Vec::new();
            for variant in &data.variants {
                if !matches!(variant.fields, Fields::Unit) {
                    return Err(Error::new(
                        variant.span(),
                        "`Shape` can only be derived for enums whose variants have no fields",
                    ));
                }
                let attrs = SerdeAttrs::parse(&variant.attrs, Target::Variant)?;
                if attrs.skip {
                    continue;
                }
                names.push(match attrs.rename {
                    Some(name) => name,
                    None => rename_variant(&unraw(&variant.ident), container.rename_all),
                });
            }
            quote! {
                #shape_ty::Compound(#sdk::protocol::CompoundShape::Enum(
                    ::std::vec![#(::std::string::String::from(#names)),*],
                ))
            }
        }
        Data::Union(_) => {
            return Err(Error::new(
                input.ident.span(),
                "`Shape` cannot be derived for unions",
            ));
        }
    };
    let ident = &input.ident;
    let mut generics = input.generics.clone();
    for param in generics.type_params_mut() {
        param.bounds.push(syn::parse_quote!(#sdk::shape::Shaped));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #sdk::shape::Shaped for #ident #ty_generics #where_clause {
            fn shape() -> #shape_ty {
                #body
            }
        }
    })
}

fn unraw(ident: &syn::Ident) -> String {
    let s = ident.to_string();
    s.strip_prefix("r#").map(str::to_owned).unwrap_or(s)
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Container,
    Field,
    Variant,
}

/// The serde case conventions `rename_all` accepts.
#[derive(Clone, Copy)]
enum Case {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl Case {
    fn parse(lit: &LitStr) -> syn::Result<Self> {
        Ok(match lit.value().as_str() {
            "lowercase" => Case::Lower,
            "UPPERCASE" => Case::Upper,
            "PascalCase" => Case::Pascal,
            "camelCase" => Case::Camel,
            "snake_case" => Case::Snake,
            "SCREAMING_SNAKE_CASE" => Case::ScreamingSnake,
            "kebab-case" => Case::Kebab,
            "SCREAMING-KEBAB-CASE" => Case::ScreamingKebab,
            other => {
                return Err(Error::new(
                    lit.span(),
                    format!("unknown rename_all rule `{other}`"),
                ));
            }
        })
    }
}

/// A variant name (`PascalCase` in Rust) as serde renames it.
fn rename_variant(name: &str, case: Option<Case>) -> String {
    let snake = || {
        let mut out = String::new();
        for (i, c) in name.char_indices() {
            if c.is_uppercase() && i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        }
        out
    };
    match case {
        None | Some(Case::Pascal) => name.to_owned(),
        Some(Case::Lower) => name.to_ascii_lowercase(),
        Some(Case::Upper) => name.to_ascii_uppercase(),
        Some(Case::Camel) => {
            let mut chars = name.chars();
            match chars.next() {
                Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        }
        Some(Case::Snake) => snake(),
        Some(Case::ScreamingSnake) => snake().to_ascii_uppercase(),
        Some(Case::Kebab) => snake().replace('_', "-"),
        Some(Case::ScreamingKebab) => snake().to_ascii_uppercase().replace('_', "-"),
    }
}

/// A field name (`snake_case` in Rust) as serde renames it.
fn rename_field(name: &str, case: Option<Case>) -> String {
    let pascal = || {
        let mut out = String::new();
        let mut capitalize = true;
        for c in name.chars() {
            if c == '_' {
                capitalize = true;
            } else if capitalize {
                out.push(c.to_ascii_uppercase());
                capitalize = false;
            } else {
                out.push(c);
            }
        }
        out
    };
    match case {
        None | Some(Case::Lower | Case::Snake) => name.to_owned(),
        Some(Case::Upper | Case::ScreamingSnake) => name.to_ascii_uppercase(),
        Some(Case::Pascal) => pascal(),
        Some(Case::Camel) => {
            let p = pascal();
            let mut chars = p.chars();
            match chars.next() {
                Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        }
        Some(Case::Kebab) => name.replace('_', "-"),
        Some(Case::ScreamingKebab) => name.to_ascii_uppercase().replace('_', "-"),
    }
}

/// The serde attributes that bear on a shape.
#[derive(Default)]
struct SerdeAttrs {
    rename: Option<String>,
    rename_all: Option<Case>,
    skip: bool,
    skip_if: bool,
    default: bool,
}

impl SerdeAttrs {
    fn parse(attrs: &[syn::Attribute], target: Target) -> syn::Result<Self> {
        let mut out = SerdeAttrs::default();
        for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
            attr.parse_nested_meta(|meta| {
                let key = meta
                    .path
                    .get_ident()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                match key.as_str() {
                    "rename" => {
                        let lit: LitStr = meta.value().map_err(|_| {
                            meta.error("`Shape` supports only `rename = \"...\"`")
                        })?.parse()?;
                        out.rename = Some(lit.value());
                    }
                    "rename_all" if target == Target::Container => {
                        let lit: LitStr = meta.value().map_err(|_| {
                            meta.error("`Shape` supports only `rename_all = \"...\"`")
                        })?.parse()?;
                        out.rename_all = Some(Case::parse(&lit)?);
                    }
                    "skip" | "skip_serializing" => out.skip = true,
                    "skip_serializing_if" => {
                        out.skip_if = true;
                        let _: LitStr = meta.value()?.parse()?;
                    }
                    "default" => {
                        out.default = true;
                        if meta.input.peek(syn::Token![=]) {
                            let _: LitStr = meta.value()?.parse()?;
                        }
                    }
                    "flatten" | "tag" | "untagged" | "content" | "transparent" | "with"
                    | "serialize_with" | "deserialize_with" | "remote" | "into" | "from"
                    | "try_from" => {
                        return Err(meta.error(format!(
                            "`#[serde({key})]` changes how the value is encoded, so `Shape` cannot be derived; implement `Shaped` by hand"
                        )));
                    }
                    _ => {
                        // Other serde attributes (`deny_unknown_fields`,
                        // `alias`, `bound`, ...) do not change what is
                        // written; skip any value they take.
                        if meta.input.peek(syn::Token![=]) {
                            let _: syn::Expr = meta.value()?.parse()?;
                        } else if meta.input.peek(syn::token::Paren) {
                            let content;
                            syn::parenthesized!(content in meta.input);
                            let _: TokenStream2 = content.parse()?;
                        }
                    }
                }
                Ok(())
            })?;
        }
        Ok(out)
    }
}

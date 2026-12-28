//! Implementation of the `inline-blob` facade. Use its `blob!` macro instead.

mod archive;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{quote, quote_spanned};
use std::{env, path::PathBuf};
use syn::{
    Error, Expr, Ident, Lit, LitStr, Result, Token, Visibility,
    parse::{Parse, ParseStream},
    parse_macro_input,
    punctuated::Punctuated,
    spanned::Spanned,
};

struct Blob {
    dir: LitStr,
    target: LitStr,
    vis: Visibility,
    keyword: Token![static],
    name: Ident,
    path: Expr,
}

impl Parse for Blob {
    fn parse(input: ParseStream) -> Result<Self> {
        let dir = input.parse()?;
        input.parse::<Token![,]>()?;
        let target = input.parse()?;
        input.parse::<Token![,]>()?;
        let vis = input.parse()?;
        let keyword = input.parse()?;
        let name = input.parse()?;
        input.parse::<Token![,]>()?;
        let path = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        Ok(Self {
            dir,
            target,
            vis,
            keyword,
            name,
            path,
        })
    }
}

// None leaves expansion of other valid include_bytes! expressions to rustc.
fn evaluate(expr: &Expr) -> Result<Option<String>> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(s) => Ok(Some(s.value())),
            _ => Ok(None),
        },
        Expr::Paren(p) => evaluate(&p.expr),
        Expr::Group(g) => evaluate(&g.expr),
        Expr::Macro(call) => {
            let mac = &call.mac;
            let args = || mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated);
            if mac.path.is_ident("concat") {
                let mut path = String::new();
                for arg in args()? {
                    let Some(part) = evaluate(&arg)? else {
                        return Ok(None);
                    };
                    path.push_str(&part);
                }
                Ok(Some(path))
            } else if mac.path.is_ident("env") {
                let args = args()?;
                let key = args
                    .first()
                    .ok_or_else(|| Error::new(mac.span(), "expected environment variable name"))?;
                let Some(var) = evaluate(key)? else {
                    return Ok(None);
                };
                env::var(&var).map(Some).map_err(|err| {
                    Error::new(key.span(), format!("environment variable {var:?}: {err}"))
                })
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

// FAILED(2026-12-28): Using only the wrapper path -> Cargo moved -L but reused the old wrapper. Now: Follow the relocated native search path.
fn native_dir(original: String) -> PathBuf {
    for arg in env::args_os() {
        if let Some(dir) = arg
            .to_str()
            .and_then(|s| s.trim_start_matches("-L").strip_prefix("native="))
        {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() && dir.ends_with("inline-blob-native") {
                return dir;
            }
        }
    }
    original.into()
}

fn linking() -> bool {
    let mut args = env::args_os();
    if let Some(exe) = args.next() {
        let exe = PathBuf::from(exe);
        if exe
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().starts_with("rust-analyzer"))
        {
            return false;
        }
    }
    let mut metadata_only = false;
    for arg in args {
        if let Some(emit) = arg.to_str().and_then(|s| s.strip_prefix("--emit=")) {
            if emit
                .split(',')
                .any(|kind| kind == "link" || kind.starts_with("link="))
            {
                return true;
            }
            metadata_only = true;
        }
    }
    !metadata_only
}

fn expand(blob: Blob) -> Result<Tokens> {
    let Blob {
        dir,
        target,
        vis,
        keyword,
        name,
        path,
    } = blob;
    let target = target.value();
    let include = quote_spanned!(keyword.span=> ::core::include_bytes!(#path));
    let format = archive::Format::for_target(&target);
    let value = if format.is_some() {
        evaluate(&path)?
    } else {
        None
    };
    let (Some(format), Some(value)) = (format, value) else {
        let placement = matches!(
            format,
            Some(archive::Format::Elf(object::elf::EM_X86_64, _))
        )
        .then(|| {
            let section = format!(".lrodata.{}", name.to_string().to_lowercase());
            quote!(#[unsafe(link_section = #section)])
        });
        return Ok(quote! {
            #[used]
            #placement
            #vis static #name: [::core::primitive::u8; #include.len()] = *#include;
        });
    };
    let mut file = PathBuf::from(value);
    if file.is_relative() {
        let caller = keyword
            .span
            .unwrap()
            .local_file()
            .ok_or_else(|| Error::new(path.span(), "cannot locate calling source file"))?;
        file = caller.with_file_name(file);
    }
    let dir = native_dir(dir.value());
    let (id, len) = archive::publish(&file, &dir, &target, format, linking()).map_err(|err| {
        Error::new(
            path.span(),
            format!("cannot embed {}: {err}", file.display()),
        )
    })?;
    let len =
        usize::try_from(len).map_err(|_| Error::new(path.span(), "file too large for host"))?;
    let lib = format!("inline_blob_{id}");
    let symbol = format!("__{lib}");
    // FAILED(2026-12-28): Checking length in a const initializer -> rustc copied the asset into rmeta. Now: Type-check it in an unused function.
    // SAFETY: the linked hidden object holds exactly len initialized bytes in a
    // read-only section for the program's lifetime. Every bit pattern is valid.
    Ok(quote! {
        const _: () = {
            #[allow(dead_code)]
            fn track_file() {
                let _: &[::core::primitive::u8; #len] = #include;
            }
        };
        #[link(name = #lib, kind = "static", modifiers = "+bundle")]
        unsafe extern "C" {
            #[link_name = #symbol]
            #vis safe static #name: [::core::primitive::u8; #len];
        }
    })
}

#[proc_macro]
pub fn blob(input: TokenStream) -> TokenStream {
    expand(parse_macro_input!(input as Blob))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

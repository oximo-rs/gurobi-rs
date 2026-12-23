//! See the readme.md in this directory for an overview of this build script.
use anyhow::Context;

use proc_macro2::{Ident, Literal, TokenStream};
use quote::{format_ident, quote};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ffi::CString;
use std::fmt;
use std::fmt::Write;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Clone, Eq, PartialEq)]
enum ParseError {
    Dtype(String),
    Otype(String),
    CsvFile(Option<csv::Position>),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            ParseError::Dtype(s) => &format!("error parsing data type: {s}"),
            ParseError::Otype(s) => &format!("error parsing object type: {s}"),
            ParseError::CsvFile(Some(pos)) => &format!(
                "error parsing CSV record {} (line {}, byte {})",
                pos.record(),
                pos.line(),
                pos.byte()
            ),
            ParseError::CsvFile(None) => "error parsing CSV",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for ParseError {}

#[derive(Hash, Debug, Eq, PartialEq, Copy, Clone, Ord, PartialOrd, Serialize, Deserialize)]
enum DataType {
    #[serde(rename = "dbl")]
    Double,
    #[serde(rename = "int")]
    Int,
    #[serde(rename = "chr")]
    Char,
    #[serde(rename = "str")]
    Str,
    #[serde(rename = "custom")]
    Custom,
}

impl FromStr for DataType {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<DataType, Self::Err> {
        let dt = match s {
            "custom" => DataType::Custom,
            "int" => DataType::Int,
            "chr" => DataType::Char,
            "str" => DataType::Str,
            "dbl" => DataType::Double,
            _ => {
                return Err(ParseError::Dtype(
                    "expected `custom`, `int`, `chr`, `str` or `dbl`".to_string(),
                ));
            }
        };
        Ok(dt)
    }
}

impl DataType {
    fn ident_fragment(self) -> Option<&'static str> {
        use DataType::*;
        match self {
            Double => Some("Double"),
            Int => Some("Int"),
            Char => Some("Char"),
            Str => Some("Str"),
            Custom => None,
        }
    }

    fn doc_description(self) -> Option<&'static str> {
        use DataType::*;
        match self {
            Double => Some("double (`f64`)"),
            Int => Some("integer (`i32`)"),
            Char => Some("`char`"),
            Str => Some("string (`String`)"),
            Custom => None,
        }
    }
}

#[derive(Hash, Debug, Eq, PartialEq, Copy, Clone, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(clippy::upper_case_acronyms)]
enum ObjType {
    Model,
    Var,
    Constr,
    #[serde(rename = "gconstr")]
    GenConstr,
    QConstr,
    SOS,
    NLConstr,
}

impl FromStr for ObjType {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<ObjType, Self::Err> {
        let dt = match s {
            "model" => ObjType::Model,
            "var" => ObjType::Var,
            "constr" => ObjType::Constr,
            "gconstr" => ObjType::GenConstr,
            "qconstr" => ObjType::QConstr,
            "sos" => ObjType::SOS,
            "nlconstr" => ObjType::NLConstr,
            _ => {
                return Err(ParseError::Otype(
                    "expected `model`, `var`, `constr`, `gconstr`, `qconstr`, `sos` or `nlconstr`"
                        .to_string(),
                ));
            }
        };
        Ok(dt)
    }
}

impl ObjType {
    fn obj_ident(self) -> Ident {
        format_ident!("{}", format!("{:?}", self))
    }

    fn needs_objattr_impl(self) -> bool {
        !matches!(self, ObjType::Model)
    }

    /// The versions in which the object type itself exists.
    fn availability(self) -> Availability {
        match self {
            ObjType::NLConstr => Availability::Gurobi14,
            _ => Availability::All,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct ParameterMeta {
    url: String,
    name: String,
    dtype: DataType,
    default: String,
    min: Option<String>,
    max: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct AttributeMeta {
    url: String,
    name: String,
    modifiable: bool,
    otype: ObjType,
    dtype: DataType,
}

fn load_json<T: DeserializeOwned>(path: impl AsRef<Path>) -> anyhow::Result<T> {
    let path = path.as_ref();
    let reader = std::io::BufReader::new(
        std::fs::File::open(path).with_context(|| format!("unable to read {path:?}"))?,
    );
    let val = serde_json::from_reader(reader)?;
    Ok(val)
}

fn get_docstring_body(name: &str, suffix: &str) -> anyhow::Result<String> {
    let path = format!("build/docstrings/body/{name}_{suffix}.md");
    let body =
        std::fs::read_to_string(&path).with_context(|| format!("unable to read {path:?}"))?;
    Ok(body)
}

fn parse_csv<T, P>(filename: &impl AsRef<Path>, row_parser: P) -> anyhow::Result<Vec<T>>
where
    P: Fn(&csv::StringRecord) -> anyhow::Result<T>,
{
    // Build the CSV reader and iterate over each record.
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_path(filename)?;
    let mut values = Vec::new();
    for result in rdr.records() {
        let row = result?;
        let val = row_parser(&row).with_context(|| ParseError::CsvFile(row.position().cloned()))?;
        values.push(val);
    }
    Ok(values)
}

pub fn str_to_ident(s: &str) -> Ident {
    Ident::new(s, proc_macro2::Span::call_site())
}

pub fn docstring_filepath(name: &str) -> String {
    let path = format!("build/docstrings/final/{name}.md");
    eprintln!("{path}");
    Path::new(&path)
        .canonicalize()
        .unwrap_or_else(|_| {
            Path::new("build/docstrings/missing.md")
                .canonicalize()
                .unwrap()
        })
        .into_os_string()
        .into_string()
        .unwrap()
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Availability {
    All,
    Gurobi13,
    Gurobi14,
}

impl Availability {
    fn parse(value: Option<&str>) -> anyhow::Result<Self> {
        match value.unwrap_or_default() {
            "" => Ok(Self::All),
            "gurobi13" => Ok(Self::Gurobi13),
            "gurobi14" => Ok(Self::Gurobi14),
            value => anyhow::bail!("unsupported feature requirement {value:?}"),
        }
    }

    fn cfg_attr(self) -> TokenStream {
        match self {
            Self::All => TokenStream::new(),
            Self::Gurobi13 => quote!(#[cfg(feature = "gurobi13")]),
            Self::Gurobi14 => quote!(#[cfg(feature = "gurobi14")]),
        }
    }
}

#[derive(Debug, Clone)]
struct EnumMember {
    name: String,
    availability: Availability,
}

type ParameterEnums = HashMap<Ident, (DataType, Vec<EnumMember>)>;
type AttributeEnums = HashMap<Ident, (ObjType, DataType, Vec<EnumMember>)>;

fn impl_as_cstr(ident: &Ident, members: &[EnumMember]) -> TokenStream {
    let arms = members.iter().map(|member| {
        let variant = str_to_ident(&member.name);
        let name = CString::new(member.name.as_str()).expect("names have no nul bytes");
        let name = Literal::c_string(&name);
        let cfg = member.availability.cfg_attr();
        quote! {
          #cfg
          Self::#variant => #name
        }
    });
    quote! {
      impl AsCStr for #ident {
        fn as_cstr(&self) -> &std::ffi::CStr {
          match self {
            #(
              #arms
            ),*
          }
        }
      }
    }
}

mod param {
    use super::*;
    pub(crate) fn parse_csv_row(
        row: &csv::StringRecord,
    ) -> anyhow::Result<(DataType, String, Availability)> {
        if !(2..=3).contains(&row.len()) {
            anyhow::bail!("row should have 2 or 3 fields");
        }
        let dtype: DataType = row[1].parse()?;
        let name = row[0].to_string();
        let availability = Availability::parse(row.get(2))?;
        Ok((dtype, name, availability))
    }

    fn get_metadata(name: &str) -> anyhow::Result<ParameterMeta> {
        load_json(format!("build/docstrings/metadata/{name}_param.json"))
    }

    fn build_docstring(name: &str) -> anyhow::Result<String> {
        let body = get_docstring_body(name, "param");
        if let Ok(body) = body {
            let meta = get_metadata(name)?;
            let mut docstring = String::new();

            if let Some(val) = meta.dtype.doc_description() {
                writeln!(docstring, "- __Type:__ {val}")?;
            }
            writeln!(docstring, "- __Default:__ {}", meta.default)?;
            if let Some(val) = &meta.min {
                writeln!(docstring, "- __Minimum:__ {val}")?;
            }
            if let Some(val) = &meta.max {
                writeln!(docstring, "- __Maximum:__ {val}")?;
            }

            docstring.push_str("\n\n");
            docstring.push_str(&body);
            docstring.push_str("\n\n");
            writeln!(docstring, "[Reference manual]({}).", meta.url)?;
            Ok(docstring)
        } else {
            // body?;
            let fallback = std::fs::read_to_string("build/docstrings/missing.md")?;
            Ok(fallback)
        }
    }

    fn gen_variant(member: &EnumMember) -> TokenStream {
        let ident = str_to_ident(&member.name);
        let docstring = build_docstring(&member.name).unwrap();
        let cfg = member.availability.cfg_attr();
        quote! {
          #cfg
          #[doc=#docstring]
          #ident
        }
    }

    fn gen_type(ts: &mut TokenStream, ident: &Ident, members: &[EnumMember]) -> anyhow::Result<()> {
        let variants = members.iter().map(gen_variant);

        let decl = quote! {
          #[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
          pub enum #ident {
            #(
              #variants
            ),*
          }
        };
        ts.extend(decl);
        ts.extend(impl_as_cstr(ident, members));
        Ok(())
    }

    pub(super) fn generate_src(
        path: impl AsRef<Path>,
        enums: &ParameterEnums,
    ) -> anyhow::Result<()> {
        let mut ts = quote! {
          use crate::util::AsCStr;
        };

        for (ident, (_, members)) in enums {
            gen_type(&mut ts, ident, members)?;
        }

        let exports: Vec<_> = enums.keys().collect();
        ts.extend(quote! {
          pub(super) mod enum_exports {
            #(
              pub use super::#exports;
            )*
          }

          pub mod variant_exports {
            #(
              #[doc(inline)]
              pub use super::#exports::*;
            )*
          }
        });

        std::fs::write(path, ts.to_string())?;
        Ok(())
    }

    pub(crate) fn group_into_enums(
        attrs: impl IntoIterator<Item = (DataType, String, Availability)>,
    ) -> ParameterEnums {
        let mut map = ParameterEnums::new();
        for (dt, name, availability) in attrs {
            let ident = dt
                .ident_fragment()
                .map(|dt| format_ident!("{}Param", dt))
                .expect("not implemented");
            let member = EnumMember { name, availability };

            match map.entry(ident) {
                Entry::Occupied(mut e) => {
                    let (_, members) = e.get_mut();
                    members.push(member);
                }
                Entry::Vacant(e) => {
                    e.insert((dt, vec![member]));
                }
            }
        }
        map
    }
}

mod attrs {
    use super::*;
    pub(crate) fn parse_csv_row(
        row: &csv::StringRecord,
    ) -> anyhow::Result<(ObjType, DataType, String, Availability)> {
        if !(3..=4).contains(&row.len()) {
            anyhow::bail!("row should have 3 or 4 fields");
        }
        let obj: ObjType = row[2].parse()?;
        let dtype: DataType = row[1].parse()?;
        let name = row[0].to_string();
        let availability = Availability::parse(row.get(3))?;
        Ok((obj, dtype, name, availability))
    }

    fn get_metadata(name: &str) -> anyhow::Result<AttributeMeta> {
        load_json(format!("build/docstrings/metadata/{name}_attr.json"))
    }

    fn build_docstring(name: &str) -> anyhow::Result<String> {
        let body = get_docstring_body(name, "attr");
        if let Ok(body) = body {
            let meta = get_metadata(name)?;
            let mut docstring = String::new();

            writeln!(
                docstring,
                "- __Modifiable:__ {}",
                if meta.modifiable { "Yes" } else { "No" }
            )?;
            if let Some(val) = meta.dtype.doc_description() {
                writeln!(docstring, "- __Type:__ {val}")?;
            }

            docstring.push_str("\n\n");
            docstring.push_str(&body);
            docstring.push_str("\n\n");
            writeln!(docstring, "[Reference manual]({}).", meta.url)?;
            Ok(docstring)
        } else {
            // body?;
            let fallback = std::fs::read_to_string("build/docstrings/missing.md")?;
            Ok(fallback)
        }
    }

    fn gen_variant(member: &EnumMember) -> TokenStream {
        let ident = str_to_ident(&member.name);
        let docstring = build_docstring(&member.name).unwrap();
        let cfg = member.availability.cfg_attr();
        quote! {
          #cfg
          #[doc=#docstring]
          #ident
        }
    }

    fn add_dtype_marker_impl(ts: &mut TokenStream, target: &Ident, d: DataType, o: ObjType) {
        let ident = format_ident!("{}Attr", d.ident_fragment().unwrap());
        let cfg = o.availability().cfg_attr();
        ts.extend(quote! {
          #cfg
          impl #ident for #target {}
        });
    }

    fn add_otype_marker_impl(ts: &mut TokenStream, target: &Ident, o: ObjType) {
        let ident = o.obj_ident();
        let cfg = o.availability().cfg_attr();
        ts.extend(quote! {
          #cfg
          impl ObjAttr for #target {
            type Obj = #ident;
          }
        });
    }

    fn gen_type(
        ts: &mut TokenStream,
        ident: &Ident,
        d: DataType,
        o: ObjType,
        members: &[EnumMember],
    ) -> anyhow::Result<()> {
        let variants = members.iter().map(gen_variant);
        let cfg = o.availability().cfg_attr();
        ts.extend(quote! {
          #cfg
          #[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
          pub enum #ident {
            #(
              #variants
            ),*
          }
        });
        let as_cstr = impl_as_cstr(ident, members);
        ts.extend(quote! { #cfg #as_cstr });

        if !matches!(d, DataType::Custom) {
            add_dtype_marker_impl(ts, ident, d, o);
        } else {
            assert_eq!(members.len(), 1);
        }

        if o.needs_objattr_impl() {
            add_otype_marker_impl(ts, ident, o);
        }

        Ok(())
    }

    pub(super) fn generate_src(
        path: impl AsRef<Path>,
        enums: &AttributeEnums,
    ) -> anyhow::Result<()> {
        let mut ts = quote! {
          use crate::util::AsCStr;
          use super::{IntAttr, CharAttr, StrAttr, DoubleAttr, ObjAttr, Var, Constr, GenConstr, QConstr, SOS};
          #[cfg(feature = "gurobi14")]
          use super::NLConstr;
        };

        for (ident, (o, d, members)) in enums {
            gen_type(&mut ts, ident, *d, *o, members)?;
        }

        let exports: Vec<_> = enums.keys().collect();
        let cfgs: Vec<_> = enums
            .values()
            .map(|(o, _, _)| o.availability().cfg_attr())
            .collect();
        ts.extend(quote! {
          pub(super) mod enum_exports {
            #(
              #cfgs
              pub use super::{#exports};
            )*
          }

          pub mod variant_exports {
            #(
              #cfgs
              pub use super::#exports::*;
            )*
          }
        });

        std::fs::write(path, ts.to_string())?;
        Ok(())
    }

    pub(crate) fn group_into_enums(
        attrs: impl IntoIterator<Item = (ObjType, DataType, String, Availability)>,
    ) -> AttributeEnums {
        let mut map = AttributeEnums::new();
        for (ot, dt, name, availability) in attrs {
            let ident = dt.ident_fragment().map_or_else(
                || format_ident!("{}{}Attr", ot.obj_ident(), &name),
                |dt| format_ident!("{}{}Attr", ot.obj_ident(), dt),
            );
            let member = EnumMember { name, availability };

            match map.entry(ident) {
                Entry::Occupied(mut e) => {
                    let (_, _, members) = e.get_mut();
                    members.push(member);
                }
                Entry::Vacant(e) => {
                    e.insert((ot, dt, vec![member]));
                }
            }
        }
        map
    }
}

#[allow(dead_code)]
fn debug_src_code(src: &TokenStream) -> anyhow::Result<()> {
    std::fs::write("build/debug.rs", src.to_string())?;
    std::process::Command::new("rustfmt")
        .arg("build/debug.rs")
        .output()?;
    Ok(())
}

fn get_data_path(name: &str) -> PathBuf {
    let mut p = PathBuf::from_str(env!("CARGO_MANIFEST_DIR")).unwrap();
    p.push("build");
    p.push(name);
    p
}

fn get_output_path(name: &str) -> PathBuf {
    let mut p = PathBuf::from_str(&std::env::var("OUT_DIR").unwrap()).unwrap();
    p.push(name);
    p
}

fn main() -> anyhow::Result<()> {
    println!("cargo:rerun-if-changed=build/params.csv");
    println!("cargo:rerun-if-changed=build/main.rs");
    println!("cargo:rerun-if-changed=build/attrs.csv");
    println!("cargo:rerun-if-changed=build/docstrings");

    let attr_data = get_data_path("attrs.csv");
    let param_data = get_data_path("params.csv");
    let param_list =
        parse_csv(&param_data, param::parse_csv_row).context("failed to read parameter CSV")?;
    let enums = param::group_into_enums(param_list);
    param::generate_src(get_output_path("param_enums.rs"), &enums)?;

    let attr_list =
        parse_csv(&attr_data, attrs::parse_csv_row).context("failed to read attribute CSV")?;
    let enums = attrs::group_into_enums(attr_list);
    attrs::generate_src(get_output_path("attr_enums.rs"), &enums)?;

    Ok(())
}

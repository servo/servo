// Forked from sea-query-rusqlite 0.8.0 (MIT OR Apache-2.0):
// https://github.com/SeaQL/sea-query/tree/f4f75ea470ce25572f3d3c856d6ebf1b10d6f62f/sea-query-rusqlite
//
// Adapted for rusqlite 0.44, without the bindings for optional value types.
//
// The upstream crate still requires rusqlite 0.38:
// https://github.com/SeaQL/sea-query/issues/1130
// SQLite updates already have to wait for a rusqlite release. Waiting for this
// crate as well delays them too much, especially security fixes.
//
// This can go away when upstream supports a recent rusqlite, or when Servo
// doesn't use SeaQuery anymore.

#![forbid(unsafe_code)]

pub use rusqlite;
use rusqlite::types::{Assign, Null};
use rusqlite::{Result, ToSql};
use sea_query::query::*;
use sea_query::{OptionEnum, QueryBuilder, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct RusqliteValue(pub sea_query::Value);
#[derive(Clone, Debug, PartialEq)]
pub struct RusqliteValues(pub Vec<RusqliteValue>);

impl RusqliteValues {
    pub fn as_params(&self) -> Vec<&dyn ToSql> {
        self.0
            .iter()
            .map(|x| {
                let y: &dyn ToSql = x;
                y
            })
            .collect()
    }
}

pub trait RusqliteBinder {
    fn build_rusqlite<T: QueryBuilder>(&self, query_builder: T) -> (String, RusqliteValues);
}

macro_rules! impl_rusqlite_binder {
    ($l:ident) => {
        impl RusqliteBinder for $l {
            fn build_rusqlite<T: QueryBuilder>(
                &self,
                query_builder: T,
            ) -> (String, RusqliteValues) {
                let (query, values) = self.build(query_builder);
                (
                    query,
                    RusqliteValues(values.into_iter().map(RusqliteValue).collect()),
                )
            }
        }
    };
}

impl_rusqlite_binder!(SelectStatement);
impl_rusqlite_binder!(UpdateStatement);
impl_rusqlite_binder!(InsertStatement);
impl_rusqlite_binder!(DeleteStatement);
impl_rusqlite_binder!(WithQuery);

impl ToSql for RusqliteValue {
    fn to_sql(&self, out: Assign<'_>) -> Result<()> {
        macro_rules! opt_string_to_sql {
            ( $v: expr ) => {
                match $v {
                    Some(v) => v.to_sql(out),
                    None => Null.to_sql(out),
                }
            };
        }

        match &self.0 {
            Value::Bool(v) => v.to_sql(out),
            Value::TinyInt(v) => v.to_sql(out),
            Value::SmallInt(v) => v.to_sql(out),
            Value::Int(v) => v.to_sql(out),
            Value::BigInt(v) => v.to_sql(out),
            Value::TinyUnsigned(v) => v.to_sql(out),
            Value::SmallUnsigned(v) => v.to_sql(out),
            Value::Unsigned(v) => v.to_sql(out),
            Value::BigUnsigned(v) => v.to_sql(out),
            Value::Float(v) => v.to_sql(out),
            Value::Double(v) => v.to_sql(out),
            Value::String(v) => match v {
                Some(v) => v.as_str().to_sql(out),
                None => Null.to_sql(out),
            },
            Value::Enum(v) => match v {
                OptionEnum::Some(v) => v.value.as_ref().to_sql(out),
                OptionEnum::None(_) => Null.to_sql(out),
            },
            Value::Char(v) => opt_string_to_sql!(v.map(|v| v.to_string())),
            Value::Bytes(v) => match v {
                Some(v) => v.as_slice().to_sql(out),
                None => Null.to_sql(out),
            },
            // Embedders may enable additional SeaQuery value types through feature unification.
            #[allow(unreachable_patterns)]
            _ => Err(rusqlite::Error::ToSqlConversionFailure(
                "unsupported SeaQuery value type".into(),
            )),
        }
    }
}

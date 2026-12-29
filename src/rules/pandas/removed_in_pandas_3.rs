use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/removed-in-pandas-3",
    name: "removed-in-pandas-3",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace APIs removed in pandas 3.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::{check, check_expr, check_stmt};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::range_in_parent;
    use crate::rules::pandas::{
        Receiver, chain_replacement, emit_typed, has_column_axis, has_comment, is_module_name,
        is_repeatable, is_true, last_argument_end, lists_every_argument, literal, qualified_in,
        receiver_source, replacement, single_argument,
    };
    use crate::types::TypeEvidence;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::helpers::any_over_body;
    use ruff_python_ast::{CmpOp, Expr, ExprAttribute, ExprCall, Stmt};
    use ruff_text_size::{Ranged, TextRange};

    use crate::edits::{expression_edit, has_valid_import_binding, remove_keyword_argument};
    use regex::Regex;
    use ruff_python_ast::{Keyword, StmtTry};
    use std::sync::LazyLock;

    fn api(range: TextRange, member: &str) -> Evidence {
        Evidence::new(
            range,
            Fact::Type(TypeEvidence::matched_with(
                vec![],
                Some(member.into()),
                Some("Resolved library API".into()),
            )),
        )
    }

    fn report(
        checker: &mut Checker<'_>,
        range: TextRange,
        evidence: &Evidence,
        message: impl Into<String>,
        fix: Option<Fix>,
    ) {
        // Several removed arguments can have the same source of evidence.
        emit_typed(
            checker,
            RULE.since("3.0"),
            range,
            message,
            evidence.clone(),
            fix,
        );
    }

    fn removal_candidate(call: &ExprCall, name: &str) -> bool {
        let args = &call.arguments;
        let keyword = |key| args.find_keyword(key).is_some();
        let string_at = |index| {
            args.args
                .get(index)
                .is_some_and(Expr::is_string_literal_expr)
        };
        match name {
            "applymap" | "as_matrix" | "tshift" => true,
            "iteritems" | "pad" | "save" | "mad" | "is_lexsorted" => args.is_empty(),
            "first" | "last" => single_argument(call).is_some_and(Expr::is_string_literal_expr),
            "astype" => matches!(
                single_argument(call).and_then(literal),
                Some("timedelta64[D]" | "datetime64[D]")
            ),
            "fillna" => keyword("method"),
            "groupby" => has_column_axis(args),
            "to_excel" => keyword("encoding"),
            "to_csv" => keyword("line_terminator") || string_at(1),
            "between_time" => keyword("include_start") || keyword("include_end"),
            "resample" | "asfreq" | "floor" | "ceil" | "round" | "rolling" | "snap"
            | "to_period" => string_at(0) || !args.keywords.is_empty(),
            "shift" => string_at(1) || keyword("freq") || keyword("rule"),
            "pct_change" => keyword("fill_method") || keyword("freq") || keyword("rule"),
            _ => false,
        }
    }

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
        if let Some(path) = qualified_in(checker, &call.func, "pandas") {
            let segments = path.segments();
            let member = match segments {
                ["pandas", member] => *member,
                ["pandas", "tseries", "frequencies", "to_offset"] => "to_offset",
                _ => return,
            };
            let evidence = api(call.func.range(), &format!("pandas.{member}"));
            module_call(checker, call, member, &evidence);
            arguments(checker, call, member, &evidence, true);
            return;
        }
        let Some(attr) = call.func.as_attribute_expr() else {
            return;
        };
        if !removal_candidate(call, name)
            || is_module_name(checker, &attr.value)
            || attr
                .value
                .as_name_expr()
                .is_some_and(|n| matches!(n.id.as_str(), "pd" | "pandas" | "np" | "numpy"))
        {
            return;
        }
        let Some(proof) = Receiver::infer(checker, &attr.value) else {
            return;
        };
        // A string selection can produce either a Series or a DataFrame
        // (duplicate labels). Only use the base for methods shared by both.
        let proof = if !proof.known()
            && matches!(name, "fillna" | "iteritems" | "pad")
            && let Some(sub) = attr.value.as_subscript_expr()
            && sub.slice.is_string_literal_expr()
            && let Some(frame) = Receiver::infer(checker, &sub.value).filter(Receiver::frame)
        {
            frame
        } else {
            proof
        };
        method_call_removal(checker, call, attr, &proof);
        arguments(
            checker,
            call,
            name,
            &proof.evidence,
            proof.frame_or_series(),
        );
    }

    fn module_call(checker: &mut Checker<'_>, call: &ExprCall, name: &str, evidence: &Evidence) {
        let arg = single_argument(call);
        let args = &call.arguments;
        let message = match name {
            "set_option" | "option_context"
                if args
                    .args
                    .first()
                    .and_then(literal)
                    .is_some_and(|s| s.contains("use_inf_as_na")) =>
            {
                "The option mode.use_inf_as_na was removed. Replace infinities explicitly."
            }
            "to_numeric"
                if args.find_keyword("errors").and_then(|k| literal(&k.value))
                    == Some("ignore") =>
            {
                "to_numeric no longer accepts errors='ignore'. Catch the error or use errors='coerce'."
            }
            "value_counts" if arg.is_some() => {
                let fix = call.func.as_attribute_expr().map(|attr| {
                    Fix::unsafe_edits(
                        Edit::range_replacement("Series".into(), attr.attr.range()),
                        [Edit::insertion(".value_counts()".into(), call.end())],
                    )
                });
                report(
                    checker,
                    call.range(),
                    evidence,
                    "Call value_counts on a Series instead of pandas.value_counts.",
                    fix,
                );
                return;
            }
            "Int64Index" | "UInt64Index" | "Float64Index" if arg.is_some() => {
                let fix = call.func.as_attribute_expr().and_then(|attr| {
                    if !checker.can_insert_quoted_string() {
                        return None;
                    }
                    let dtype = name.strip_suffix("Index")?.to_ascii_lowercase();
                    let end = last_argument_end(checker, args)?;
                    Some(Fix::unsafe_edits(
                        Edit::range_replacement("Index".into(), attr.attr.range()),
                        [Edit::insertion(format!(", dtype=\"{dtype}\""), end)],
                    ))
                });
                report(
                    checker,
                    call.range(),
                    evidence,
                    format!("pandas.{name} was removed. Use Index with an explicit dtype."),
                    fix,
                );
                return;
            }
            _ => return,
        };
        report(checker, call.range(), evidence, message, None);
    }

    fn method_call_removal(
        checker: &mut Checker<'_>,
        call: &ExprCall,
        attr: &ExprAttribute,
        proof: &Receiver,
    ) {
        let name = attr.attr.as_str();
        let empty = call.arguments.is_empty();
        let rename = |new: &str| Edit::range_replacement(new.into(), attr.attr.range());
        let suffix = |new: &str| chain_replacement(checker, attr, call.end(), new.into());
        let (message, fix) = match name {
            "applymap" => {
                let edit = rename("map");
                let fix = if proof.frame() {
                    Fix::safe_edit(edit)
                } else {
                    Fix::unsafe_edit(edit)
                };
                (
                    "DataFrame.applymap was removed. Use map instead.",
                    Some(fix),
                )
            }
            "fillna" => {
                let Some(method) = call.arguments.find_keyword("method") else {
                    return;
                };
                (
                    "fillna(method=...) was removed. Call ffill or bfill instead.",
                    fill_method(checker, call, attr, method, proof.frame_or_series()),
                )
            }
            "iteritems" | "pad" if empty => {
                if name == "pad"
                    && attr
                        .value
                        .as_attribute_expr()
                        .is_some_and(|a| a.attr.as_str() == "str")
                {
                    return;
                }
                let (message, new) = if name == "iteritems" {
                    ("iteritems was removed. Use items instead.", "items")
                } else {
                    ("pad was removed. Use ffill instead.", "ffill")
                };
                let edit = rename(new);
                (
                    message,
                    Some(if proof.frame_or_series() {
                        Fix::safe_edit(edit)
                    } else {
                        Fix::unsafe_edit(edit)
                    }),
                )
            }
            "save"
                if empty
                    && checker
                        .slice(&*attr.value)
                        .to_ascii_lowercase()
                        .contains("writer") =>
            {
                (
                    "ExcelWriter.save was removed. Use close or a with statement.",
                    Some(Fix::unsafe_edit(rename("close"))),
                )
            }
            "as_matrix" => (
                "as_matrix was removed. Select the columns and call to_numpy.",
                empty.then(|| Fix::unsafe_edit(rename("to_numpy"))),
            ),
            "mad" if empty => {
                let value = receiver_source(checker, call);
                let fix = (is_repeatable(&attr.value) && !has_comment(checker, call.range())).then(
                    || {
                        Fix::unsafe_edit(expression_edit(
                            checker,
                            call.range(),
                            format!("({value} - {value}.mean()).abs().mean()"),
                        ))
                    },
                );
                (
                    "mad was removed. Average the absolute deviations from the mean.",
                    fix,
                )
            }
            "is_lexsorted" if empty => (
                "is_lexsorted was removed. Use is_monotonic_increasing.",
                suffix("is_monotonic_increasing"),
            ),
            "tshift" => ("tshift was removed. Use shift with freq instead.", None),
            "first" | "last" if single_argument(call).is_some_and(Expr::is_string_literal_expr) => {
                (
                    "Time-offset first and last were removed. Use a .loc slice.",
                    None,
                )
            }
            "astype" => match single_argument(call).and_then(literal) {
                Some("timedelta64[D]") => (
                    "Use dt.days instead of casting a timedelta to days.",
                    suffix("dt.days"),
                ),
                Some("datetime64[D]") => (
                    "Use dt.normalize() instead of casting a datetime to days.",
                    suffix("dt.normalize()"),
                ),
                _ => return,
            },
            _ => return,
        };
        let variant = RULE
            .since("3.0")
            .optional_replacement((name == "applymap").then_some(&[2, 1]));
        emit_typed(
            checker,
            variant,
            call.range(),
            message,
            proof.evidence.clone(),
            fix,
        );
    }

    fn fill_method(
        checker: &Checker<'_>,
        call: &ExprCall,
        attr: &ExprAttribute,
        method: &Keyword,
        safe: bool,
    ) -> Option<Fix> {
        let new = match literal(&method.value)? {
            "ffill" | "pad" => "ffill",
            "bfill" | "backfill" => "bfill",
            _ => return None,
        };
        let args = &call.arguments;
        if !args.args.is_empty()
            || !args.keywords.iter().all(|k| {
                matches!(
                    k.arg.as_deref(),
                    Some("method" | "limit" | "axis" | "inplace")
                )
            })
        {
            return None;
        }
        let remove = remove_keyword_argument(args, method, checker.tokens(), checker.source())?;
        let edit = Edit::range_replacement(new.into(), attr.attr.range());
        Some(if safe {
            Fix::safe_edits(edit, [remove])
        } else {
            Fix::unsafe_edits(edit, [remove])
        })
    }

    fn arguments(
        checker: &mut Checker<'_>,
        call: &ExprCall,
        name: &str,
        evidence: &Evidence,
        safe: bool,
    ) {
        let args = &call.arguments;
        if matches!(name, "read_csv" | "read_table" | "to_csv")
            && let [path, sep @ Expr::StringLiteral(_)] = args.args.as_ref()
            && !path.is_starred_expr()
            && args.keywords.is_empty()
        {
            let start = range_in_parent(checker, sep, args.into()).start();
            let edit = Edit::insertion("sep=".into(), start);
            report(
                checker,
                call.range(),
                evidence,
                "The separator is keyword-only. Pass sep= explicitly.",
                Some(if safe {
                    Fix::safe_edit(edit)
                } else {
                    Fix::unsafe_edit(edit)
                }),
            );
        }
        for kw in &args.keywords {
            if let Some(key) = kw.arg.as_deref() {
                keyword(checker, call, name, kw, evidence, safe);
                if let Some(kind) = frequency_kind(name, key) {
                    frequency(checker, &kw.value, kind, evidence, safe);
                }
            }
        }
        let positional = match name {
            "to_offset" if args.find_keyword("is_period").is_none() => {
                if let Some(freq) = args.find_argument_value("freq", 0) {
                    frequency(checker, freq, Frequency::Datetime, evidence, safe);
                }
                None
            }
            "floor" | "ceil" | "round" | "rolling" | "snap" => Some((0, Frequency::Datetime)),
            "resample" => Some((0, Frequency::Either)),
            "asfreq" => Some((0, Frequency::AsFreq)),
            "shift" => Some((1, Frequency::Either)),
            "to_period" => Some((0, Frequency::Period)),
            "Period" => Some((1, Frequency::Period)),
            "Timedelta" | "to_timedelta" => {
                if let Some(text) = args.args.first() {
                    frequency(checker, text, Frequency::Duration, evidence, safe);
                }
                Some((1, Frequency::Unit))
            }
            _ => None,
        };
        if let Some((index, kind)) = positional
            && let Some(expr) = args.args.get(index)
        {
            frequency(checker, expr, kind, evidence, safe);
        }
    }

    fn squeeze(checker: &mut Checker<'_>, call: &ExprCall, kw: &Keyword, evidence: &Evidence) {
        let args = &call.arguments;
        let remove = || remove_keyword_argument(args, kw, checker.tokens(), checker.source());
        if is_true(&kw.value)
            && !checker.slice(call).contains(['\r', '\n'])
            && lists_every_argument(args)
            && args.find_keyword("iterator").is_none()
            && args.find_keyword("chunksize").is_none()
        {
            let fix = remove()
                .filter(|_| checker.can_insert_quoted_string())
                .map(|edit| {
                    Fix::unsafe_edits(
                        edit,
                        [Edit::insertion(".squeeze(\"columns\")".into(), call.end())],
                    )
                });
            report(
                checker,
                call.range(),
                evidence,
                "Call squeeze('columns') on the result instead of passing squeeze=True.",
                fix,
            );
        } else {
            let fix = remove()
                .filter(|_| kw.value.as_boolean_literal_expr().is_some_and(|b| !b.value))
                .map(Fix::unsafe_edit);
            report(
                checker,
                kw.range(),
                evidence,
                "This reader no longer takes squeeze.",
                fix,
            );
        }
    }

    fn keyword(
        checker: &mut Checker<'_>,
        call: &ExprCall,
        name: &str,
        kw: &Keyword,
        evidence: &Evidence,
        safe: bool,
    ) {
        let Some(arg) = kw.arg.as_ref() else {
            return;
        };
        let args = &call.arguments;
        let value = &kw.value;
        let text = literal(value);
        let remove = || remove_keyword_argument(args, kw, checker.tokens(), checker.source());
        let drop_arg = || remove().map(Fix::unsafe_edit);
        let no_conflict = |key| args.find_keyword(key).is_none() && lists_every_argument(args);
        let (message, fix) = match (name, arg.as_str()) {
            ("read_csv" | "read_table", "delim_whitespace") => {
                let fix = match value.as_boolean_literal_expr().map(|b| b.value) {
                    Some(true)
                        if no_conflict("sep")
                            && no_conflict("delimiter")
                            && args.args.len() <= 1
                            && checker.can_insert_quoted_string()
                            && !has_comment(checker, kw.range()) =>
                    {
                        Some(Fix::safe_edit(Edit::range_replacement(
                            r#"sep=r"\s+""#.into(),
                            kw.range(),
                        )))
                    }
                    Some(false) => drop_arg(),
                    _ => None,
                };
                (
                    "delim_whitespace was removed. Use a whitespace separator instead.",
                    fix,
                )
            }
            (
                "read_csv" | "read_table",
                "verbose" | "infer_datetime_format" | "mangle_dupe_cols",
            )
            | ("to_excel", "encoding") => ("Drop this removed argument.", drop_arg()),
            (
                "read_csv" | "read_table",
                "error_bad_lines" | "warn_bad_lines" | "prefix" | "keep_date_col",
            ) => (
                "This reader argument was removed. Use on_bad_lines for malformed rows.",
                None,
            ),
            ("read_csv" | "read_table" | "read_excel", "squeeze") => {
                return squeeze(checker, call, kw, evidence);
            }
            ("to_csv", "line_terminator") => {
                let edit = Edit::range_replacement("lineterminator".into(), arg.range());
                (
                    "Use lineterminator instead of line_terminator.",
                    no_conflict("lineterminator").then(|| {
                        if safe {
                            Fix::safe_edit(edit)
                        } else {
                            Fix::unsafe_edit(edit)
                        }
                    }),
                )
            }
            ("date_range" | "bdate_range", "closed")
                if no_conflict("inclusive") && matches!(text, Some("left" | "right")) =>
            {
                (
                    "Use inclusive instead of closed.",
                    Some(Fix::unsafe_edit(Edit::range_replacement(
                        "inclusive".into(),
                        arg.range(),
                    ))),
                )
            }
            ("to_datetime", "infer_datetime_format")
            | ("Timestamp", "freq")
            | ("date_range" | "bdate_range", "closed") => {
                let drop = name == "Timestamp"
                    || name == "to_datetime"
                    || (value.is_none_literal_expr() && no_conflict("inclusive"));
                let follows = args
                    .iter_source_order()
                    .next()
                    .is_some_and(|a| a.start() < kw.start());
                (
                    "This argument was removed in pandas 3.",
                    if drop && follows { drop_arg() } else { None },
                )
            }
            ("to_datetime", "errors") if text == Some("ignore") => {
                ("to_datetime no longer accepts errors='ignore'.", None)
            }
            ("pct_change", "fill_method")
                if matches!(text, Some("pad" | "ffill" | "bfill" | "backfill")) =>
            {
                ("Fill missing values before calling pct_change.", None)
            }
            ("groupby", "axis") if has_column_axis(args) => (
                "groupby no longer takes axis. Transpose the frame first.",
                None,
            ),
            ("between_time", "include_start" | "include_end")
            | ("read_csv" | "read_table" | "read_excel", "date_parser")
            | ("resample", "loffset" | "base" | "kind") => {
                ("This argument was removed in pandas 3.", None)
            }
            _ => return,
        };
        let variant = RULE
            .since("3.0")
            .optional_replacement((arg.as_str() == "line_terminator").then_some(&[1, 5]));
        emit_typed(
            checker,
            variant,
            kw.range(),
            format!("{name}({arg}=...): {message}"),
            evidence.clone(),
            fix,
        );
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Frequency {
        Datetime,
        Either,
        AsFreq,
        Period,
        Duration,
        Unit,
        InferComparison,
        IndexComparison,
    }

    fn frequency_kind(name: &str, key: &str) -> Option<Frequency> {
        Some(match (name, key) {
            (
                "date_range" | "bdate_range" | "timedelta_range" | "interval_range"
                | "DatetimeIndex" | "TimedeltaIndex" | "Grouper" | "floor" | "ceil" | "round"
                | "rolling" | "snap",
                "freq" | "window",
            ) => Frequency::Datetime,
            ("resample" | "shift" | "pct_change", "freq" | "rule") => Frequency::Either,
            ("asfreq", "freq" | "rule") => Frequency::AsFreq,
            ("period_range" | "to_period" | "Period" | "PeriodIndex", "freq") => Frequency::Period,
            ("Timedelta" | "to_timedelta", "unit") => Frequency::Unit,
            ("Grouper" | "resample", "offset") => Frequency::Duration,
            _ => return None,
        })
    }

    fn frequency(
        checker: &mut Checker<'_>,
        expr: &Expr,
        kind: Frequency,
        evidence: &Evidence,
        safe: bool,
    ) {
        static ALIAS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^([0-9]*)(C?B?[MQY]|SM|B?AS?|C?B?H|[TSLUN])(-[A-Z]{3})?$")
                .expect("pandas frequency pattern is valid")
        });
        static DURATION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(\s*[0-9]+\s*)([TLUN])$").expect("pandas timedelta pattern is valid")
        });
        let Some(part) = expr
            .as_string_literal_expr()
            .and_then(|s| s.as_single_part_string())
        else {
            return;
        };
        let text = part.value.as_ref();
        let pattern = if kind == Frequency::Duration {
            &DURATION
        } else {
            &ALIAS
        };
        let Some(captures) = pattern.captures(text) else {
            return;
        };
        let (multiple, unit) = (&captures[1], &captures[2]);
        let suffix = captures.get(3).map_or("", |m| m.as_str());
        let time = matches!(unit, "H" | "T" | "S" | "L" | "U" | "N");
        let period = matches!(unit, "M" | "Q" | "Y");
        let comparison = matches!(
            kind,
            Frequency::InferComparison | Frequency::IndexComparison
        );
        if (!suffix.is_empty() && (time || comparison || matches!(unit, "BH" | "CBH")))
            || (kind == Frequency::Period && !time && unit != "A")
            || (kind == Frequency::AsFreq && period)
            || (kind == Frequency::Unit
                && (!multiple.is_empty() || !matches!(unit, "T" | "L" | "U" | "N")))
            || (comparison
                && !(matches!(unit, "H" | "T" | "S")
                    || (kind == Frequency::InferComparison && unit == "M")))
        {
            return;
        }
        if unit == "A" && matches!(kind, Frequency::Either | Frequency::AsFreq) {
            report(
                checker,
                expr.range(),
                evidence,
                "Use YE for datetimes or Y for periods, keeping the multiplier and month.",
                None,
            );
            return;
        }
        let new = match unit {
            "T" => "min",
            "L" => "ms",
            "U" => "us",
            "N" => "ns",
            "H" => "h",
            "S" => "s",
            "BH" => "bh",
            "CBH" => "cbh",
            "A" if kind == Frequency::Period => "Y",
            "A" | "Y" => "YE",
            "AS" => "YS",
            "BA" | "BY" => "BYE",
            "BAS" => "BYS",
            "M" => "ME",
            "Q" => "QE",
            "BM" => "BME",
            "BQ" => "BQE",
            "SM" => "SME",
            "CBM" => "CBME",
            _ => return,
        };
        let replacement = format!("{multiple}{new}{suffix}");
        let message = if comparison {
            format!("Pandas returns {replacement} instead of {text}.")
        } else if period && kind == Frequency::Either {
            format!("Use {replacement} for datetimes. {text} still denotes a period.")
        } else {
            format!("The alias {text} was removed. Use {replacement}.")
        };
        let edit = Edit::range_replacement(replacement, part.content_range());
        let fix = if safe && !comparison && !(period && kind == Frequency::Either) {
            Fix::safe_edit(edit)
        } else {
            Fix::unsafe_edit(edit)
        };
        emit_typed(
            checker,
            RULE.since("3.0").replacement(&[2, 2]),
            expr.range(),
            message,
            evidence.clone(),
            Some(fix),
        );
    }

    pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
        match expr {
            Expr::Compare(compare) => {
                let [left, right] = compare.operands.as_ref() else {
                    return;
                };
                if !matches!(compare.ops.as_ref(), [CmpOp::Eq | CmpOp::NotEq]) {
                    return;
                }
                match left {
                    Expr::Call(call)
                        if qualified_in(checker, &call.func, "pandas").is_some_and(|q| {
                            matches!(
                                q.segments(),
                                ["pandas", "infer_freq"]
                                    | ["pandas", "tseries", "frequencies", "infer_freq"]
                            )
                        }) =>
                    {
                        frequency(
                            checker,
                            right,
                            Frequency::InferComparison,
                            &api(call.func.range(), "pandas.infer_freq"),
                            false,
                        );
                    }
                    Expr::Attribute(attr) if attr.attr.as_str() == "freqstr" => {
                        if let Some(proof) = Receiver::infer(checker, &attr.value) {
                            frequency(
                                checker,
                                right,
                                Frequency::IndexComparison,
                                &proof.evidence,
                                false,
                            );
                        }
                    }
                    _ => {}
                }
            }
            Expr::Subscript(sub) => {
                if let Some(attr) = sub
                    .value
                    .as_attribute_expr()
                    .filter(|a| a.attr.as_str() == "ix")
                    && let Some(proof) = Receiver::infer(checker, &attr.value)
                {
                    report(
                        checker,
                        expr.range(),
                        &proof.evidence,
                        "ix was removed. Use loc for labels or iloc for positions.",
                        Some(Fix::unsafe_edit(Edit::range_replacement(
                            "loc".into(),
                            attr.attr.range(),
                        ))),
                    );
                }
            }
            Expr::Attribute(attr) if attr.ctx.is_load() => attribute(checker, expr, attr),
            _ => {}
        }
    }

    fn attribute<'a>(checker: &mut Checker<'a>, expr: &'a Expr, attr: &ExprAttribute) {
        let name = attr.attr.as_str();
        let parent_call = checker
            .semantic()
            .current_expression_parent()
            .and_then(Expr::as_call_expr)
            .filter(|c| c.func.range() == expr.range());
        if matches!(
            name,
            "week" | "weekofyear" | "is_monotonic" | "lexsort_depth"
        ) {
            if parent_call.is_some() {
                return;
            }
            let Some(proof) = Receiver::infer(checker, &attr.value) else {
                return;
            };
            let (message, fix) = match name {
                "week" | "weekofyear"
                    if attr
                        .value
                        .as_attribute_expr()
                        .is_some_and(|a| a.attr.as_str() == "dt") =>
                {
                    (
                        "Use dt.isocalendar().week.",
                        Some(Fix::unsafe_edit(Edit::range_replacement(
                            "isocalendar().week".into(),
                            attr.attr.range(),
                        ))),
                    )
                }
                "lexsort_depth" => ("lexsort_depth was removed in pandas 3.", None),
                "is_monotonic"
                    if !attr
                        .value
                        .as_name_expr()
                        .is_some_and(|n| matches!(n.id.as_str(), "self" | "cls")) =>
                {
                    let edit = Edit::range_replacement(
                        "is_monotonic_increasing".into(),
                        attr.attr.range(),
                    );
                    (
                        "Use is_monotonic_increasing.",
                        Some(if proof.series_or_index() {
                            Fix::safe_edit(edit)
                        } else {
                            Fix::unsafe_edit(edit)
                        }),
                    )
                }
                _ => return,
            };
            report(checker, expr.range(), &proof.evidence, message, fix);
            return;
        }
        let Some(path) = qualified_in(checker, expr, "pandas") else {
            return;
        };
        let (message, fix) = match path.segments() {
            ["pandas", "np", _] => {
                let fix = (has_valid_import_binding(checker, "np", &["numpy"], expr.start())
                    && !has_comment(checker, attr.value.range()))
                .then(|| Fix::safe_edit(expression_edit(checker, attr.value.range(), "np".into())));
                ("pandas.np was removed. Import numpy directly.", fix)
            }
            ["pandas", "io", "json", "json_normalize"] => {
                let fix = attr
                    .value
                    .as_attribute_expr()
                    .and_then(|a| a.value.as_attribute_expr())
                    .filter(|a| {
                        checker
                            .semantic()
                            .matches_qualified_name(&a.value, &["pandas"])
                            && !has_comment(checker, attr.value.range())
                    })
                    .map(|a| {
                        Fix::safe_edit(expression_edit(
                            checker,
                            attr.value.range(),
                            checker.slice(&*a.value).into(),
                        ))
                    });
                (
                    "Use pandas.json_normalize instead of pandas.io.json.json_normalize.",
                    fix,
                )
            }
            ["pandas", "Int64Index" | "UInt64Index" | "Float64Index"] => {
                if parent_call.and_then(single_argument).is_some() {
                    return;
                }
                (
                    "This index class was removed. Use pandas.Index with an explicit dtype.",
                    None,
                )
            }
            ["pandas", "datetime"]
            | ["pandas", "errors", "SettingWithCopyWarning"]
            | ["pandas", "core", "common", "SettingWithCopyWarning"] => {
                ("This pandas name was removed.", None)
            }
            _ => return,
        };
        let variant = RULE
            .since("3.0")
            .optional_replacement((name == "json_normalize").then_some(&[1, 0]));
        emit_typed(
            checker,
            variant,
            expr.range(),
            message,
            api(expr.range(), &path.to_string()),
            fix,
        );
    }

    pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
        let mut fix = None;
        let message = match stmt {
            Stmt::Try(s) => return handlers(checker, s),
            Stmt::Import(s)
                if s.names
                    .iter()
                    .any(|a| a.name.as_str() == "pandas.util.testing") =>
            {
                "pandas.util.testing was removed. Use pandas.testing."
            }
            Stmt::ImportFrom(s) if s.level == 0 => {
                let has = |name: &str| s.names.iter().any(|a| a.name.as_str() == name);
                match s.module.as_deref() {
                    Some("pandas.io.json") if has("json_normalize") => {
                        if let Some(module) = &s.module
                            && matches!(s.names.as_slice(),[one] if one.asname.is_none())
                        {
                            fix = Some(Fix::unsafe_edit(Edit::range_replacement(
                                "pandas".into(),
                                module.range(),
                            )));
                        }
                        "Import json_normalize from pandas."
                    }
                    Some("pandas.errors" | "pandas.core.common")
                        if has("SettingWithCopyWarning") =>
                    {
                        "SettingWithCopyWarning was removed."
                    }
                    Some("pandas.util") if has("testing") => "Use pandas.testing.",
                    Some("pandas.util.testing") => "Use pandas.testing.",
                    _ => return,
                }
            }
            Stmt::Assign(a)
                if a.targets.iter().any(|t| {
                    qualified_in(checker, t, "pandas").is_some_and(|p| {
                        p.segments() == ["pandas", "options", "mode", "use_inf_as_na"]
                    })
                }) =>
            {
                "mode.use_inf_as_na was removed. Replace infinities explicitly."
            }
            _ => return,
        };
        report(
            checker,
            stmt.range(),
            &api(stmt.range(), checker.slice(stmt)),
            message,
            fix,
        );
    }

    fn handlers<'a>(checker: &mut Checker<'a>, stmt: &'a StmtTry) {
        if stmt.handlers.is_empty() {
            return;
        }
        let localize = |e: &Expr| {
            e.as_call_expr()
                .and_then(|c| c.func.as_attribute_expr())
                .is_some_and(|a| a.attr.as_str() == "localize")
        };
        let pandas_time = |e: &Expr| {
            e.as_attribute_expr().is_some_and(|a| {
                matches!(
                    a.attr.as_str(),
                    "dt" | "tz_localize"
                        | "tz_convert"
                        | "floor"
                        | "ceil"
                        | "round"
                        | "shift"
                        | "resample"
                        | "normalize"
                ) || checker.resolves_unambiguously_to_module(&a.value, "pandas")
            })
        };
        if any_over_body(&stmt.body, localize) || !any_over_body(&stmt.body, pandas_time) {
            return;
        }
        for handler in &stmt.handlers {
            let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
            let Some(ty) = h.type_.as_deref() else {
                continue;
            };
            let errors = ty
                .as_tuple_expr()
                .map_or_else(|| std::slice::from_ref(ty), |t| t.elts.as_slice());
            if errors.iter().any(|e| {
                e.as_name_expr().is_some_and(|name| {
                    matches!(
                        name.id.as_str(),
                        "ValueError" | "Exception" | "BaseException"
                    )
                })
            }) {
                continue;
            }
            for (index, error) in errors.iter().enumerate() {
                let Some(path) = qualified_in(checker, error, "pytz") else {
                    continue;
                };
                if !matches!(path.segments(), ["pytz", _] | ["pytz", "exceptions", _])
                    || !matches!(
                        path.segments().last(),
                        Some(&("AmbiguousTimeError" | "NonExistentTimeError" | "InvalidTimeError"))
                    )
                {
                    continue;
                }
                let fix = if !ty.is_tuple_expr() {
                    replacement(
                        checker,
                        error.range(),
                        format!("({}, ValueError)", checker.slice(error)),
                    )
                } else if index + 1 == errors.len() {
                    Some(Fix::unsafe_edit(Edit::insertion(
                        ", ValueError".into(),
                        range_in_parent(checker, error, ty.into()).end(),
                    )))
                } else {
                    None
                };
                report(
                    checker,
                    error.range(),
                    &api(error.range(), &path.to_string()),
                    "Pandas 3 raises ValueError for ambiguous or nonexistent times. Catch it as well.",
                    fix,
                );
            }
        }
    }
}

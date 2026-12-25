# Compatibility discovery issue index

These issues record the original observations of checkout `eb24cc50`.
Some issues have since been fixed or consolidated; this index preserves their
discovery history. Consult [manifest.json](manifest.json) for the current active
gaps and exact Ferric observations; `.out` always records CLIPS 6.30 behavior.
A future fix must remove/update its manifest characterization.

The fixes for #320 to #346 resolved the gaps listed below. The manifest still
characterizes four [accepted permanent output/format divergences](../../../docs/compatibility.md#accepted-utf-8-and-format-divergences)
and fifteen [CLIPS 6.30 condition defects](../../../docs/compatibility.md#clips-630-condition-defects)
that Ferric does not copy ([#484](https://github.com/plx/ferric-rules/issues/484), and
[#522](https://github.com/plx/ferric-rules/issues/522) for
[two multislots with two multifields each](patterns/522_gap_two_multislots_with_two_multifields.clp)),
one case of [an action with an evaluation error](procedural/546_gap_action_with_an_error.clp),
which CLIPS completes and Ferric [does not](../../../docs/compatibility.md#rhs-evaluation-errors),
and two of [sequence expansions that CLIPS handles wrongly](../../../docs/compatibility.md#multifield-functions),
[nested in an operand](stdlib/546_gap_nested_sequence.clp) and
[empty in a fact query](queries/546_gap_empty_sequence_in_a_query.clp)
([#546](https://github.com/plx/ferric-rules/issues/546) for all three).
Three of the condition defects concern rules that are added over existing facts, and one
what a reset does with rules that start with a negation.

The equal-salience ties of [#400](https://github.com/plx/ferric-rules/issues/400)
that depend on shared negative joins and on groups of conditions conform since
[#479](https://github.com/plx/ferric-rules/issues/479), and the focus history of
late rules since [#480](https://github.com/plx/ferric-rules/issues/480). Two orders
remain: that of
[rules that place the `$?` of one pattern differently](patterns/479_gap_join_shared_across_places_of_a_multifield_breadth.clp),
and that of the matches that a `not` releases if a
[call decides in which way a fact blocks them](patterns/479_gap_split_that_a_call_decides_on.clp).

A CLIPS reset retracts the old facts one at a time, so a rule can be active for a
moment and its auto-focus stays. Ferric drops them at once; that is an
[accepted difference](../../../docs/compatibility.md#clearing-working-memory)
([#529](https://github.com/plx/ferric-rules/issues/529)) with
[one case](lifecycle/529_gap_reset_pushes_a_transient_focus.clp).

In CLIPS an ordered relation belongs to a module, in Ferric
[all modules share it](../../../docs/compatibility.md#facts-are-global)
([#525](https://github.com/plx/ferric-rules/issues/525)). Three cases record this:
[a fact of another module](modules/525_gap_fact_of_another_module.clp),
[one name in two modules](modules/525_gap_one_name_in_two_modules.clp) and
[an `initial-fact` that is not imported](modules/525_gap_initial_fact_is_not_imported.clp).
Relations that modules [import](modules/525_relations_shared_by_import.clp) conform.

Historical issue descriptions below are not a substitute for the exact observations
in the manifest.

One [#483](https://github.com/plx/ferric-rules/issues/483) case preserves the
explicit limit of four nested quantifiers, with its CLIPS golden and the exact,
located Ferric load error:
[five nested groups](patterns/483_gap_five_nested_groups.clp). The
[#405](https://github.com/plx/ferric-rules/issues/405) cases and the other #483
cases conform.

27 distinct new issues were opened during this discovery pass; existing tracked
gaps were linked without opening duplicates. No engine repairs are included.

| Issue | Behavior at discovery | Cases |
|---|---|---|
| [#320](https://github.com/plx/ferric-rules/issues/320) | ordered fact patterns do not enforce field cardinality | [facts/003_ordered_exact_arity.clp](facts/003_ordered_exact_arity.clp), [facts/016_ordered_empty_pattern_arity.clp](facts/016_ordered_empty_pattern_arity.clp), [patterns/007_anonymous_single_field.clp](patterns/007_anonymous_single_field.clp) |
| [#321](https://github.com/plx/ferric-rules/issues/321) | ordered multifield variables before fixed fields fail to match | [patterns/010_multifield_middle_capture.clp](patterns/010_multifield_middle_capture.clp), [patterns/030_multifield_prefix_capture.clp](patterns/030_multifield_prefix_capture.clp), [patterns/031_multifield_middle_empty.clp](patterns/031_multifield_middle_empty.clp), [patterns/035_multifield_split.clp](patterns/035_multifield_split.clp) |
| [#322](https://github.com/plx/ferric-rules/issues/322) | template multislot patterns bind scalar values instead of matching sequences | [patterns/011_template_multislot_capture.clp](patterns/011_template_multislot_capture.clp), [patterns/032_template_multislot_whole_capture.clp](patterns/032_template_multislot_whole_capture.clp), [patterns/033_template_multislot_single_field.clp](patterns/033_template_multislot_single_field.clp) |
| [#323](https://github.com/plx/ferric-rules/issues/323) | bare unrestricted defmethod parameters are rejected | [generics/bare-method-parameter.clp](generics/bare-method-parameter.clp), [generics/unrestricted-fallback.clp](generics/unrestricted-fallback.clp) |
| [#324](https://github.com/plx/ferric-rules/issues/324) | fact-query expressions return empty defaults despite matching facts | [queries/any-factp-match.clp](queries/any-factp-match.clp), [queries/any-factp-filter.clp](queries/any-factp-filter.clp), [queries/find-fact-first.clp](queries/find-fact-first.clp), [queries/find-all-facts-count.clp](queries/find-all-facts-count.clp), [queries/find-all-facts-filter.clp](queries/find-all-facts-filter.clp) |
| [#325](https://github.com/plx/ferric-rules/issues/325) | action query predicates cannot evaluate query slot references | [queries/do-for-all-facts-filter.clp](queries/do-for-all-facts-filter.clp), [queries/query-cartesian-product.clp](queries/query-cartesian-product.clp) |
| [#326](https://github.com/plx/ferric-rules/issues/326) | fact-query traversal does not preserve assertion order | [queries/do-for-fact-first.clp](queries/do-for-fact-first.clp), [queries/do-for-all-facts-order.clp](queries/do-for-all-facts-order.clp) |
| [#327](https://github.com/plx/ferric-rules/issues/327) | query-bound fact variables cannot be retracted inside query bodies | [queries/delayed-query-retract.clp](queries/delayed-query-retract.clp) |
| [#328](https://github.com/plx/ferric-rules/issues/328) | fact-address pattern bindings are unavailable to introspection expressions | [queries/fact-index-address.clp](queries/fact-index-address.clp), [queries/fact-existence-lifecycle.clp](queries/fact-existence-lifecycle.clp), [queries/fact-relation-ordered.clp](queries/fact-relation-ordered.clp), [queries/fact-relation-template.clp](queries/fact-relation-template.clp), [queries/fact-slot-value-single.clp](queries/fact-slot-value-single.clp), [queries/fact-slot-value-multislot.clp](queries/fact-slot-value-multislot.clp), [queries/fact-slot-value-implied.clp](queries/fact-slot-value-implied.clp), [queries/fact-slot-names-template.clp](queries/fact-slot-names-template.clp), [queries/fact-slot-names-implied.clp](queries/fact-slot-names-implied.clp) |
| [#329](https://github.com/plx/ferric-rules/issues/329) | fact-index exposes internal slot-map identity instead of assertion index | [queries/query-fact-index.clp](queries/query-fact-index.clp) |
| [#330](https://github.com/plx/ferric-rules/issues/330) | allow local variable binding and parameter rebinding in deffunctions | [procedural/007_function_local_bind.clp](procedural/007_function_local_bind.clp), [procedural/008_function_parameter_rebind.clp](procedural/008_function_parameter_rebind.clp) |
| [#331](https://github.com/plx/ferric-rules/issues/331) | accept case clauses inside switch actions | [procedural/033_switch_matching_case.clp](procedural/033_switch_matching_case.clp), [procedural/034_switch_default.clp](procedural/034_switch_default.clp), [procedural/035_switch_type_sensitive.clp](procedural/035_switch_type_sensitive.clp) |
| [#332](https://github.com/plx/ferric-rules/issues/332) | preserve selected operand types in min and max | [stdlib/009_minimum_mixed_types.clp](stdlib/009_minimum_mixed_types.clp), [stdlib/010_maximum_mixed_types.clp](stdlib/010_maximum_mixed_types.clp) |
| [#333](https://github.com/plx/ferric-rules/issues/333) | match round at positive half-integer ties | [stdlib/011_round_half_boundaries.clp](stdlib/011_round_half_boundaries.clp) |
| [#334](https://github.com/plx/ferric-rules/issues/334) | support variadic numeric comparisons | [stdlib/046_numeric_equal_chain.clp](stdlib/046_numeric_equal_chain.clp), [stdlib/047_numeric_less_chain.clp](stdlib/047_numeric_less_chain.clp), [stdlib/048_numeric_greater_chain.clp](stdlib/048_numeric_greater_chain.clp), [stdlib/049_numeric_inequality_chain.clp](stdlib/049_numeric_inequality_chain.clp), [stdlib/065_numeric_less_equal_chain.clp](stdlib/065_numeric_less_equal_chain.clp), [stdlib/066_numeric_greater_equal_chain.clp](stdlib/066_numeric_greater_equal_chain.clp) |
| [#335](https://github.com/plx/ferric-rules/issues/335) | accept SYMBOL arguments to str-length | [stdlib/045_string_length_symbol.clp](stdlib/045_string_length_symbol.clp) |
| [#336](https://github.com/plx/ferric-rules/issues/336) | clamp substring start indices below one | [stdlib/036_substring_clipped_bounds.clp](stdlib/036_substring_clipped_bounds.clp) |
| [#337](https://github.com/plx/ferric-rules/issues/337) | match str-index for an empty search string | [stdlib/038_string_index_empty_needle.clp](stdlib/038_string_index_empty_needle.clp) |
| [#338](https://github.com/plx/ferric-rules/issues/338) | parse only the first token in string-to-field | [stdlib/041_string_to_field_first_token.clp](stdlib/041_string_to_field_first_token.clp) |
| [#339](https://github.com/plx/ferric-rules/issues/339) | preserve quoted fields when parsing explode$ | [stdlib/042_explode_quoted_fields.clp](stdlib/042_explode_quoted_fields.clp) |
| [#340](https://github.com/plx/ferric-rules/issues/340) | honor zero padding in format integer directives | [stdlib/067_format_zero_padding.clp](stdlib/067_format_zero_padding.clp) |
| [#341](https://github.com/plx/ferric-rules/issues/341) | return nil for out-of-range nth$ indices | [stdlib/053_nth_out_of_bounds.clp](stdlib/053_nth_out_of_bounds.clp), [stdlib/069_nth_negative_index.clp](stdlib/069_nth_negative_index.clp), [stdlib/070_nth_excessive_index.clp](stdlib/070_nth_excessive_index.clp) |
| [#342](https://github.com/plx/ferric-rules/issues/342) | search multifield subsequences with member$ | [stdlib/055_member_subsequence.clp](stdlib/055_member_subsequence.clp) |
| [#343](https://github.com/plx/ferric-rules/issues/343) | use CLIPS ordering for builtin sort predicates | [stdlib/061_sort_comparator_direction.clp](stdlib/061_sort_comparator_direction.clp) |
| [#344](https://github.com/plx/ferric-rules/issues/344) | preserve quoted STRING fields in implode$ | [stdlib/063_implode_preserves_string_quotes.clp](stdlib/063_implode_preserves_string_quotes.clp) |
| [#345](https://github.com/plx/ferric-rules/issues/345) | quote STRING elements when printing multifields | [stdlib/068_printout_multifield_string_quotes.clp](stdlib/068_printout_multifield_string_quotes.clp) |
| [#346](https://github.com/plx/ferric-rules/issues/346) | read truncates quoted strings at whitespace | [io/read-string.clp](io/read-string.clp) |

Existing issues: [#103](https://github.com/plx/ferric-rules/issues/103) (duplicate facts), [#104](https://github.com/plx/ferric-rules/issues/104) (leading not), [#192](https://github.com/plx/ferric-rules/issues/192) (immediate focus, consolidated into #157), and [#299](https://github.com/plx/ferric-rules/issues/299) (template defaults/identity).

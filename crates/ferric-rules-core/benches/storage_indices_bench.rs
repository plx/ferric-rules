#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::too_many_lines,
    clippy::redundant_closure_for_method_calls
)]

use criterion::{black_box, criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion};
use ferric_rules_core::{
    Activation, ActivationId, ActivationSeq, Agenda, AlphaEntryType, AlphaMemory, AlphaMemoryId,
    AlphaNetwork, AtomKey, BetaMemory, BetaMemoryId, BetaNetwork, BoundValues, CompilableCondition,
    CompilablePattern, ConflictResolutionStrategy, ConstantTest, ConstantTestType, Decision, Fact,
    FactBase, FactId, MatchMemory, MatchMemoryId, ModuleId, NccGroupKey, NccMemory, NccMemoryId,
    NodeId, RecencyTag, Relation, ReteCompiler, ReteNetwork, RuleId, Salience, SlotIndex,
    StringEncoding, Symbol, SymbolTable, TemplateId, Timestamp, Token, TokenId, TokenStore, Value,
    VarMap,
};
use slotmap::SlotMap;
use smallvec::SmallVec;

fn ascii_symbols(table: &mut SymbolTable, count: usize) -> Vec<Symbol> {
    (0..count)
        .map(|idx| {
            table
                .intern_symbol(&format!("sym_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol")
        })
        .collect()
}

fn main_relation(name: Symbol) -> Relation {
    Relation {
        name,
        module: ModuleId::MAIN,
    }
}

fn ascii_relations(table: &mut SymbolTable, count: usize) -> Vec<Relation> {
    let names = ascii_symbols(table, count);
    names.into_iter().map(main_relation).collect()
}

fn fact_ids(count: usize) -> Vec<FactId> {
    let mut ids = Vec::with_capacity(count);
    let mut temp: SlotMap<FactId, ()> = SlotMap::with_key();
    for _ in 0..count {
        ids.push(temp.insert(()));
    }
    ids
}

fn template_ids(count: usize) -> Vec<TemplateId> {
    let mut ids = Vec::with_capacity(count);
    let mut temp: SlotMap<TemplateId, ()> = SlotMap::with_key();
    for _ in 0..count {
        ids.push(temp.insert(()));
    }
    ids
}

fn token_ids(count: usize) -> Vec<TokenId> {
    let mut ids = Vec::with_capacity(count);
    let mut temp: SlotMap<TokenId, ()> = SlotMap::with_key();
    for _ in 0..count {
        ids.push(temp.insert(()));
    }
    ids
}

fn bench_symbol_table_ascii_intern(c: &mut Criterion) {
    let names: Vec<String> = (0..128).map(|idx| format!("bench_symbol_{idx}")).collect();

    c.bench_function("symbol_table_ascii_intern_cycle", |b| {
        b.iter_batched(
            SymbolTable::new,
            |mut table| {
                for _ in 0..8 {
                    for name in &names {
                        black_box(
                            table
                                .intern_symbol(name, StringEncoding::Ascii)
                                .expect("ASCII symbol"),
                        );
                    }
                }
                black_box(table.len());
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_var_map_symbol_lookup_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let mut names = Vec::with_capacity(256);

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..128 {
        names.push(
            symbols
                .intern_symbol(&format!("var_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    for idx in 0..128 {
        names.push(
            symbols
                .intern_symbol(&format!("var_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    c.bench_function("var_map_symbol_lookup_cycle", |b| {
        b.iter_batched(
            VarMap::new,
            |mut var_map| {
                for &name in &names {
                    black_box(var_map.get_or_create(name).expect("variable id"));
                }

                for &name in &names {
                    black_box(var_map.get_or_create(name).expect("variable id"));
                }

                let mut found = 0usize;
                for _ in 0..8 {
                    for &name in &names {
                        found += usize::from(var_map.lookup(name).is_some());
                    }
                }
                black_box(found);
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_compiler_bound_var_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relations = ascii_relations(&mut symbols, 8);
    let mut variables = Vec::with_capacity(32);

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_bound_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..16 {
        variables.push(
            symbols
                .intern_symbol(&format!("bound_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_bound_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    for idx in 0..16 {
        variables.push(
            symbols
                .intern_symbol(&format!("bound_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    let mut conditions = Vec::with_capacity(25);
    for pattern_idx in 0..20 {
        let base = (pattern_idx * 3) % variables.len();
        conditions.push(CompilableCondition::Pattern(CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relations[pattern_idx % relations.len()]),
            constant_tests: Vec::new(),
            variable_slots: vec![
                (SlotIndex::Ordered(0), variables[base]),
                (
                    SlotIndex::Ordered(1),
                    variables[(base + 1) % variables.len()],
                ),
                (
                    SlotIndex::Ordered(2),
                    variables[(base + 8) % variables.len()],
                ),
                (
                    SlotIndex::Ordered(3),
                    variables[(base + 2) % variables.len()],
                ),
                (
                    SlotIndex::Ordered(4),
                    variables[(base + 9) % variables.len()],
                ),
                (
                    SlotIndex::Ordered(5),
                    variables[(base + 3) % variables.len()],
                ),
            ],
            negated: false,
            exists: false,
            negated_variable_slots: Vec::new(),
            path: None,
            walk: None,
            conditions: Vec::new(),
            join_key: None,
        }));
    }

    conditions.insert(
        10,
        CompilableCondition::Ncc(vec![
            CompilableCondition::Pattern(CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relations[2]),
                constant_tests: Vec::new(),
                variable_slots: vec![
                    (SlotIndex::Ordered(0), variables[4]),
                    (SlotIndex::Ordered(1), variables[12]),
                    (SlotIndex::Ordered(2), variables[20]),
                    (SlotIndex::Ordered(3), variables[28]),
                ],
                negated: false,
                exists: false,
                negated_variable_slots: Vec::new(),
                path: None,
                walk: None,
                conditions: Vec::new(),
                join_key: None,
            }),
            CompilableCondition::Pattern(CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relations[3]),
                constant_tests: Vec::new(),
                variable_slots: vec![
                    (SlotIndex::Ordered(0), variables[6]),
                    (SlotIndex::Ordered(1), variables[14]),
                    (SlotIndex::Ordered(2), variables[22]),
                    (SlotIndex::Ordered(3), variables[30]),
                ],
                negated: false,
                exists: false,
                negated_variable_slots: Vec::new(),
                path: None,
                walk: None,
                conditions: Vec::new(),
                join_key: None,
            }),
            CompilableCondition::Pattern(CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relations[4]),
                constant_tests: Vec::new(),
                variable_slots: vec![
                    (SlotIndex::Ordered(0), variables[1]),
                    (SlotIndex::Ordered(1), variables[9]),
                    (SlotIndex::Ordered(2), variables[17]),
                    (SlotIndex::Ordered(3), variables[25]),
                ],
                negated: false,
                exists: false,
                negated_variable_slots: Vec::new(),
                path: None,
                walk: None,
                conditions: Vec::new(),
                join_key: None,
            }),
        ]),
    );

    c.bench_function("compiler_bound_var_cycle", |b| {
        b.iter_batched(
            || (ReteCompiler::new(), ReteNetwork::new(), FactBase::default()),
            |(mut compiler, mut rete, fact_base)| {
                let result = compiler
                    .compile_conditions(
                        &mut rete,
                        &fact_base,
                        RuleId(1),
                        Salience::DEFAULT,
                        &conditions,
                    )
                    .expect("compile succeeds");
                black_box((
                    result.terminal_node,
                    result.alpha_memories.len(),
                    result.var_map.len(),
                ));
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_compiler_validation_symbol_slot_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relation = main_relation(
        symbols
            .intern_symbol("validation-relation", StringEncoding::Ascii)
            .expect("ASCII symbol"),
    );
    let mut variables = Vec::with_capacity(32);

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_validate_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..16 {
        variables.push(
            symbols
                .intern_symbol(&format!("validate_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_validate_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    for idx in 0..16 {
        variables.push(
            symbols
                .intern_symbol(&format!("validate_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    let variable_slots = (0..64)
        .map(|idx| (SlotIndex::Ordered(idx), variables[idx % variables.len()]))
        .collect::<Vec<_>>();
    let conditions = vec![CompilableCondition::Pattern(CompilablePattern {
        fact_variable: None,
        sequence: None,
        entry_type: AlphaEntryType::OrderedRelation(relation),
        constant_tests: Vec::new(),
        variable_slots,
        negated: false,
        exists: false,
        negated_variable_slots: Vec::new(),
        path: None,
        walk: None,
        conditions: Vec::new(),
        join_key: None,
    })];

    c.bench_function("compiler_validation_symbol_slot_cycle", |b| {
        b.iter_batched(
            || (ReteCompiler::new(), ReteNetwork::new(), FactBase::default()),
            |(mut compiler, mut rete, fact_base)| {
                let err = compiler
                    .compile_conditions(
                        &mut rete,
                        &fact_base,
                        RuleId(1),
                        Salience::DEFAULT,
                        &conditions,
                    )
                    .expect_err("validation should fail");
                black_box(err);
            },
            BatchSize::SmallInput,
        );
    });
}

/// A single membership list, independent of the evaluator and Rete. Keep
/// preparation, destruction, and the exact sequence check outside each walk.
fn bench_fact_membership(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relation = ascii_relations(&mut symbols, 1)[0];
    let template = template_ids(1)[0];
    for ordered in [true, false] {
        let kind = if ordered { "ordered" } else { "template" };
        let mut group = c.benchmark_group(format!("fact_membership_{kind}"));
        let append = |facts: &mut FactBase| {
            if ordered {
                facts.assert_ordered(relation, SmallVec::new())
            } else {
                facts.assert_template(template, Box::default())
            }
        };
        let fill = |n: usize| {
            let mut facts = FactBase::new();
            let ids: Vec<_> = (0..n).map(|_| append(&mut facts)).collect();
            (facts, ids)
        };
        let walk = |facts: &FactBase, visit: &mut dyn FnMut(FactId, u64)| {
            let mut next = if ordered {
                facts.first_relation_fact(relation)
            } else {
                facts.first_template_fact(template)
            };
            while let Some((id, timestamp)) = next {
                visit(id, timestamp);
                next = facts.fact_successor(id);
            }
        };
        for n in [1_024, 4_096, 16_384, 65_536] {
            let (mut facts, ids) = fill(n);
            let mut seen = 0;
            walk(&facts, &mut |id, timestamp| {
                assert_eq!(id, ids[seen]);
                assert_eq!(timestamp, seen as u64);
                seen += 1;
            });
            assert_eq!(seen, n);
            group.bench_function(format!("walk_{n}"), |b| {
                b.iter(|| {
                    walk(&facts, &mut |id, timestamp| {
                        black_box((id, timestamp));
                    });
                });
            });
            for &id in &ids {
                assert_eq!(facts.retract(id).unwrap().id, id);
            }
            assert!(facts.is_empty());
        }
        group.bench_function("insert_4096", |b| {
            b.iter_batched_ref(
                FactBase::new,
                |facts| {
                    for _ in 0..4096 {
                        black_box(append(facts));
                    }
                },
                BatchSize::PerIteration,
            );
        });
        group.bench_function("retract_4096", |b| {
            b.iter_batched_ref(
                || fill(4096),
                |(facts, ids)| {
                    for &id in &*ids {
                        black_box(facts.retract(id));
                    }
                },
                BatchSize::PerIteration,
            );
        });
        group.finish();
    }
}

fn bench_fact_base_relation_index_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relations = ascii_relations(&mut symbols, 32);

    c.bench_function("fact_base_relation_index_cycle", |b| {
        b.iter_batched(
            FactBase::new,
            |mut fact_base| {
                let mut ids = Vec::with_capacity(1024);
                for idx in 0..1024 {
                    let relation = relations[idx % relations.len()];
                    ids.push(fact_base.assert_ordered(relation, SmallVec::new()));
                }

                let total_indexed: usize = relations
                    .iter()
                    .map(|&relation| fact_base.facts_by_relation(relation).count())
                    .sum();
                black_box(total_indexed);

                for id in ids {
                    black_box(fact_base.retract(id));
                }
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_fact_base_relation_symbol_index_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let mut relations = Vec::with_capacity(32);

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_relation_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        );
    }

    for idx in 0..16 {
        relations.push(main_relation(
            symbols
                .intern_symbol(&format!("rel_ascii_{idx}"), StringEncoding::Ascii)
                .expect("ASCII symbol"),
        ));
    }

    for idx in 0..512 {
        black_box(
            symbols
                .intern_symbol(&format!("pad_relation_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        );
    }

    for idx in 0..16 {
        relations.push(main_relation(
            symbols
                .intern_symbol(&format!("rel_utf8_{idx}"), StringEncoding::Utf8)
                .expect("UTF-8 symbol"),
        ));
    }

    c.bench_function("fact_base_relation_symbol_index_cycle", |b| {
        b.iter_batched(
            FactBase::new,
            |mut fact_base| {
                let mut ids = Vec::with_capacity(1024);
                for idx in 0..1024 {
                    let relation = relations[idx % relations.len()];
                    ids.push(fact_base.assert_ordered(relation, SmallVec::new()));
                }

                let total_indexed: usize = relations
                    .iter()
                    .map(|&relation| fact_base.facts_by_relation(relation).count())
                    .sum();
                black_box(total_indexed);

                for id in ids {
                    black_box(fact_base.retract(id));
                }
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_fact_base_template_index_cycle(c: &mut Criterion) {
    let templates = template_ids(32);

    c.bench_function("fact_base_template_index_cycle", |b| {
        b.iter_batched(
            FactBase::new,
            |mut fact_base| {
                let mut ids = Vec::with_capacity(1024);
                for idx in 0..1024 {
                    let template_id = templates[idx % templates.len()];
                    ids.push(
                        fact_base
                            .assert_template(template_id, Vec::<Value>::new().into_boxed_slice()),
                    );
                }

                let total_indexed: usize = templates
                    .iter()
                    .map(|&template_id| fact_base.facts_by_template(template_id).count())
                    .sum();
                black_box(total_indexed);

                for id in ids {
                    black_box(fact_base.retract(id));
                }
            },
            BatchSize::SmallInput,
        );
    });
}

/// Insert each level across many independent chains, as layers of a join
/// arrive. Keep a sparse control with most chains retracted. Only lookup of
/// the first condition from each surviving leaf is timed.
fn bench_token_parent_walk(c: &mut Criterion) {
    use ferric_rules_core::{binding::ValueRef, BoundField};

    const KEYS: usize = 512;
    let mut group = c.benchmark_group("token_parent_walk");
    for (name, depth, width, stride) in [
        ("one_3", 3, 1, 1),
        ("two_9", 9, 2, 1),
        ("two_21", 21, 2, 1),
        ("five_21", 21, 5, 1),
        ("sparse_21", 21, 2, 16),
    ] {
        group.bench_function(name, |b| {
            let mut store = TokenStore::new();
            let facts = fact_ids(KEYS * depth);
            let mut roots = Vec::with_capacity(KEYS);
            let mut leaves = vec![None; KEYS];
            for level in 0..depth {
                for (key, parent) in leaves.iter_mut().enumerate() {
                    let row = level * KEYS + key;
                    let values = (0..width)
                        .map(|place| Some(ValueRef::new(Value::Integer((row * width + place) as i64))))
                        .collect();
                    let id = store.insert(Token {
                        fact: Some(facts[row]),
                        values,
                        parent: *parent,
                        owner_node: NodeId(level as u32),
                    });
                    if level == 0 {
                        roots.push(id);
                    }
                    *parent = Some(id);
                }
            }
            for (key, root) in roots.into_iter().enumerate() {
                if key % stride != 0 {
                    assert_eq!(store.remove_cascade(root).len(), depth);
                }
            }
            let field = BoundField { node: NodeId(0), index: (width - 1) as u32 };
            let live: Vec<_> = leaves.into_iter().step_by(stride).map(Option::unwrap).collect();
            assert_eq!(live.len(), KEYS / stride);
            assert_eq!(store.len(), live.len() * depth);
            for (i, &leaf) in live.iter().enumerate() {
                let key = i * stride;
                let expected = (key * width + width - 1) as i64;
                assert!(matches!(&**store.value(leaf, field).unwrap(), Value::Integer(n) if *n == expected));
                assert!(store.collect_all_facts(leaf).iter().eq(facts.iter().skip(key).step_by(KEYS)));
            }
            store.validate_consistency().unwrap();
            b.iter(|| {
                for &leaf in &live {
                    black_box(store.value(leaf, field));
                }
            });
        });
    }
    group.finish();
}

fn bench_token_store_reverse_index_cycle(c: &mut Criterion) {
    let fact_pool = fact_ids(256);

    c.bench_function("token_store_reverse_index_cycle", |b| {
        b.iter_batched(
            TokenStore::new,
            |mut token_store| {
                let mut roots = Vec::with_capacity(64);
                let mut chain_tail = None;

                for idx in 0..512 {
                    let parent = if idx % 8 == 0 { None } else { chain_tail };
                    let token = Token {
                        fact: Some(fact_pool[idx % fact_pool.len()]),
                        values: BoundValues::new(),
                        parent,
                        owner_node: NodeId((idx % 16) as u32),
                    };
                    let token_id = token_store.insert(token);
                    if parent.is_none() {
                        roots.push(token_id);
                    }
                    chain_tail = Some(token_id);
                }

                let touched: usize = fact_pool
                    .iter()
                    .take(16)
                    .map(|&fact_id| token_store.tokens_containing(fact_id).count())
                    .sum();
                black_box(touched);

                for root in roots {
                    black_box(token_store.remove_cascade(root).len());
                }
            },
            BatchSize::SmallInput,
        );
    });
}

/// Both reverse indexes point to the same wide group of siblings. Delete in
/// a permutation that would make searching a flat list for each ID expensive.
fn bench_token_fanout_delete(c: &mut Criterion) {
    let fact = fact_ids(1)[0];
    for count in [1024, 16_384] {
        c.bench_function(&format!("token_fanout_delete_{count}"), |b| {
            let setup = || {
                let mut store = TokenStore::new();
                let root = store.insert(Token {
                    fact: None,
                    parent: None,
                    values: BoundValues::new(),
                    owner_node: NodeId(0),
                });
                let ids: Vec<_> = (0..count)
                    .map(|_| {
                        store.insert(Token {
                            fact: Some(fact),
                            parent: Some(root),
                            values: BoundValues::new(),
                            owner_node: NodeId(1),
                        })
                    })
                    .collect();
                // An odd stride visits each index of a power-of-two array once.
                let order: Vec<_> = (0..count).map(|i| ids[(i * 4051) % count]).collect();
                (store, root, order)
            };
            let delete = |(store, _, order): &mut (TokenStore, TokenId, Vec<TokenId>)| {
                for &id in order.iter() {
                    black_box(store.remove(id));
                }
            };
            let mut sample = setup();
            assert_eq!(sample.0.tokens_containing(fact).count(), count);
            assert_eq!(sample.0.children(sample.1).count(), count);
            sample.0.validate_consistency().unwrap();
            delete(&mut sample);
            assert_eq!(sample.0.len(), 1);
            assert!(sample.0.get(sample.1).is_some());
            sample.0.validate_consistency().unwrap();
            b.iter_batched_ref(setup, delete, BatchSize::PerIteration);
        });
    }
}

fn bench_alpha_network_reverse_index_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relation = main_relation(
        symbols
            .intern_symbol("alpha-item", StringEncoding::Ascii)
            .expect("ASCII symbol"),
    );

    c.bench_function("alpha_network_reverse_index_cycle", |b| {
        b.iter_batched(
            || {
                let mut network = AlphaNetwork::new();
                let entry = network.create_entry_node(AlphaEntryType::OrderedRelation(relation));
                let _ = network.create_memory(entry);
                network
            },
            |mut network| {
                let mut fact_base = FactBase::new();
                let mut asserted: Vec<(FactId, Fact)> = Vec::with_capacity(512);
                let mut accepted = 0usize;

                for _ in 0..512 {
                    let fact_id = fact_base.assert_ordered(relation, SmallVec::new());
                    let fact = fact_base
                        .get(fact_id)
                        .expect("fact must exist")
                        .fact
                        .clone();
                    accepted += network.assert_fact(fact_id, &fact).len();
                    asserted.push((fact_id, fact));
                }

                black_box(accepted);

                for (fact_id, fact) in asserted {
                    network.retract_fact(fact_id, &fact);
                }
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_alpha_node_store_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relation = main_relation(
        symbols
            .intern_symbol("alpha-node-item", StringEncoding::Ascii)
            .expect("ASCII symbol"),
    );

    c.bench_function("alpha_node_store_cycle", |b| {
        b.iter_batched(
            || {
                let mut fact_base = FactBase::new();
                let mut facts = Vec::with_capacity(256);

                for _ in 0..256 {
                    let fact_id =
                        fact_base.assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
                    let fact = fact_base
                        .get(fact_id)
                        .expect("fact must exist")
                        .fact
                        .clone();
                    facts.push((fact_id, fact));
                }

                facts
            },
            |facts| {
                let mut network = AlphaNetwork::new();
                let mut parent =
                    network.create_entry_node(AlphaEntryType::OrderedRelation(relation));

                let test = ConstantTest {
                    slot: SlotIndex::Ordered(0),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(1)),
                };

                for _ in 0..127 {
                    parent = network.create_constant_test_node(parent, test.clone());
                }

                let mut accepted = 0usize;
                for (fact_id, fact) in &facts {
                    accepted += network.assert_fact(*fact_id, fact).len();
                }

                black_box(accepted);

                for (fact_id, fact) in facts {
                    network.retract_fact(fact_id, &fact);
                }
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_alpha_memory_indexed_slots_cycle(c: &mut Criterion) {
    let mut symbols = SymbolTable::new();
    let relation = main_relation(
        symbols
            .intern_symbol("alpha-memory-item", StringEncoding::Ascii)
            .expect("ASCII symbol"),
    );

    c.bench_function("alpha_memory_indexed_slots_cycle", |b| {
        b.iter_batched(
            || {
                let mut fact_base = FactBase::new();
                let mut facts = Vec::with_capacity(256);

                for idx in 0..256 {
                    let fact_id = fact_base.assert_ordered(
                        relation,
                        smallvec::smallvec![
                            Value::Integer((idx % 8) as i64),
                            Value::Integer((idx % 16) as i64),
                            Value::Integer((idx % 32) as i64),
                        ],
                    );
                    let fact = fact_base
                        .get(fact_id)
                        .expect("fact must exist")
                        .fact
                        .clone();
                    facts.push((fact_id, fact));
                }

                (fact_base, facts)
            },
            |(fact_base, facts)| {
                let mut memory = AlphaMemory::new(AlphaMemoryId(0));
                memory.request_index(SlotIndex::Ordered(0), &fact_base);
                memory.request_index(SlotIndex::Ordered(1), &fact_base);
                memory.request_index(SlotIndex::Ordered(2), &fact_base);

                for (fact_id, fact) in &facts {
                    memory.insert(*fact_id, fact);
                }

                let lookups = [
                    memory.lookup_by_slot(
                        SlotIndex::Ordered(0),
                        &ferric_rules_core::AtomKey::Integer(3),
                    ),
                    memory.lookup_by_slot(
                        SlotIndex::Ordered(1),
                        &ferric_rules_core::AtomKey::Integer(7),
                    ),
                    memory.lookup_by_slot(
                        SlotIndex::Ordered(2),
                        &ferric_rules_core::AtomKey::Integer(15),
                    ),
                ];
                black_box(lookups);

                for (fact_id, fact) in &facts {
                    memory.remove(*fact_id, fact);
                }

                black_box(memory.len());
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_beta_fanout_index_cycle(c: &mut Criterion) {
    c.bench_function("beta_fanout_index_cycle", |b| {
        b.iter_batched(
            || {
                let alpha_mems = [
                    AlphaMemoryId(0),
                    AlphaMemoryId(1),
                    AlphaMemoryId(2),
                    AlphaMemoryId(3),
                ];
                let mut beta = BetaNetwork::new(NodeId(100_000));
                let root_id = beta.root_id();

                for &alpha_mem in &alpha_mems {
                    for _ in 0..3 {
                        let _ = beta.create_join_node(root_id, alpha_mem, Vec::new(), Vec::new());
                    }
                    for _ in 0..2 {
                        let _ = beta.create_negative_node(root_id, alpha_mem, Vec::new());
                    }
                    for _ in 0..2 {
                        let _ = beta.create_exists_node(root_id, alpha_mem, Vec::new());
                    }
                }

                (beta, alpha_mems)
            },
            |(beta, alpha_mems)| {
                let mut total = 0usize;

                for _ in 0..4096 {
                    for &alpha_mem in &alpha_mems {
                        for node in beta.subscribers_for_alpha(alpha_mem) {
                            total += 1;
                            black_box(node);
                        }
                    }
                }

                black_box(total);
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_beta_memory_store_cycle(c: &mut Criterion) {
    let token_pool = token_ids(256);

    c.bench_function("beta_memory_store_cycle", |b| {
        b.iter_batched(
            || {
                let mut beta = BetaNetwork::new(NodeId(100_000));
                let root_id = beta.root_id();

                for idx in 0..128 {
                    let alpha_mem = AlphaMemoryId((idx % 8) as u32);
                    let _ = beta.create_join_node(root_id, alpha_mem, Vec::new(), Vec::new());
                }

                let memory_ids: Vec<BetaMemoryId> = beta.memory_ids().collect();
                (beta, memory_ids)
            },
            |(mut beta, memory_ids)| {
                let mut touched = 0usize;

                for round in 0..256 {
                    let token_id = token_pool[round % token_pool.len()];
                    for &memory_id in &memory_ids {
                        if let Some(memory) = beta.get_memory_mut(memory_id) {
                            memory.insert(token_id);
                            memory.remove(token_id);
                        }

                        touched += beta.get_memory(memory_id).map_or(0, |memory| memory.len());
                    }
                }

                black_box(touched);
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_beta_match_memory_store_cycle(c: &mut Criterion) {
    let token_pool = token_ids(256);
    let fact_pool = fact_ids(128);

    c.bench_function("beta_match_memory_store_cycle", |b| {
        b.iter_batched(
            || {
                let mut beta = BetaNetwork::new(NodeId(100_000));
                let root_id = beta.root_id();

                for idx in 0..64 {
                    let alpha_mem = AlphaMemoryId((idx % 8) as u32);
                    let _ = beta.create_negative_node(root_id, alpha_mem, Vec::new());
                    let _ = beta.create_exists_node(root_id, alpha_mem, Vec::new());
                }

                let memory_ids: Vec<MatchMemoryId> = beta.match_memory_ids().collect();
                (beta, memory_ids)
            },
            |(mut beta, memory_ids)| {
                let mut touched = 0usize;

                for round in 0..256 {
                    let parent_token_id = token_pool[round % token_pool.len()];
                    let passthrough_token_id = token_pool[(round + 129) % token_pool.len()];
                    let decision = Decision {
                        fact: fact_pool[round % fact_pool.len()],
                        split: None,
                        order: round as u64,
                    };

                    for &memory_id in &memory_ids {
                        if let Some(memory) = beta.get_match_memory_mut(memory_id) {
                            memory.decide(parent_token_id, decision.clone());
                            memory.set_passed(parent_token_id, passthrough_token_id);
                            black_box(memory.take_passed(parent_token_id));
                            black_box(memory.release(parent_token_id));
                        }

                        touched += beta
                            .get_match_memory(memory_id)
                            .map_or(0, |memory| memory.decisions());
                    }
                }

                black_box(touched);
            },
            BatchSize::SmallInput,
        );
    });
}

/// The key of the group for a value that the conjunction reads.
fn ncc_group(value: usize) -> NccGroupKey {
    let value = Value::Integer(i64::try_from(value).unwrap());
    NccGroupKey::from_iter([Some(ferric_rules_core::binding::ValueRef::new(value))])
}

fn bench_beta_ncc_memory_store_cycle(c: &mut Criterion) {
    let token_pool = token_ids(512);

    c.bench_function("beta_ncc_memory_store_cycle", |b| {
        b.iter_batched(
            || {
                let mut beta = BetaNetwork::new(NodeId(100_000));

                let root = beta.root_id();
                for _ in 0..128 {
                    let (bottom, _) = beta.create_predicate_node(root, None);
                    beta.create_ncc_node(root, bottom, false, vec![], vec![], None);
                }

                let ncc_memory_ids: Vec<NccMemoryId> = beta.ncc_memory_ids().collect();
                (beta, ncc_memory_ids)
            },
            |(mut beta, ncc_memory_ids)| {
                let mut touched = 0usize;

                for round in 0..256 {
                    let parent_token_id = token_pool[round % token_pool.len()];
                    let result_token_id = token_pool[(round + 257) % token_pool.len()];
                    let passthrough_token_id = token_pool[(round + 129) % token_pool.len()];

                    for &ncc_memory_id in &ncc_memory_ids {
                        if let Some(memory) = beta.get_ncc_memory_mut(ncc_memory_id) {
                            let key = || ncc_group(round);
                            memory.enter(key(), parent_token_id);
                            memory.set_passed(parent_token_id, passthrough_token_id);
                            black_box(memory.add_result(key(), result_token_id));
                            black_box(memory.take_passed(parent_token_id));
                            memory.hold(parent_token_id, result_token_id);
                            black_box(memory.remove_result(result_token_id));
                            while memory.release_next(result_token_id).is_some() {
                                touched += 1;
                            }
                            memory.remove_parent(parent_token_id);
                        }

                        touched += beta
                            .get_ncc_memory(ncc_memory_id)
                            .map_or(0, |memory| usize::from(memory.has_entered(parent_token_id)));
                    }
                }

                black_box(touched);
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_match_memory_outer_index_cycle(c: &mut Criterion) {
    let token_pool = token_ids(256);
    let fact_pool = fact_ids(128);

    c.bench_function("match_memory_outer_index_cycle", |b| {
        b.iter_batched(
            || MatchMemory::new(MatchMemoryId(0)),
            |mut memory| {
                for idx in 0..1024 {
                    let decision = Decision {
                        fact: fact_pool[(idx * 3) % fact_pool.len()],
                        split: None,
                        order: idx as u64,
                    };
                    memory.decide(token_pool[idx % token_pool.len()], decision);
                }

                for idx in 0..64 {
                    memory.set_passed(
                        token_pool[(idx * 3) % token_pool.len()],
                        token_pool[(idx * 5 + 1) % token_pool.len()],
                    );
                }

                let mut decided = 0usize;
                for &fact_id in fact_pool.iter().take(16) {
                    decided += memory.decided_by(fact_id).count();
                }
                black_box(decided);

                for &token_id in token_pool.iter().skip(64) {
                    black_box(memory.release(token_id));
                }

                for &token_id in token_pool.iter().take(64) {
                    memory.remove_parent(token_id);
                }

                black_box(memory.decisions());
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_ncc_memory_outer_index_cycle(c: &mut Criterion) {
    let token_pool = token_ids(512);

    c.bench_function("ncc_memory_outer_index_cycle", |b| {
        b.iter_batched(
            || NccMemory::new(NccMemoryId(0)),
            |mut memory| {
                for idx in 0..256 {
                    black_box(memory.enter(ncc_group(idx), token_pool[idx]));
                    memory.set_passed(token_pool[idx], token_pool[(idx + 128) % 256]);
                }

                let mut total = 0usize;
                for idx in 0..256 {
                    let result = token_pool[idx + 256];
                    for parent in memory.add_result(ncc_group(idx), result) {
                        memory.hold(parent, result);
                        total += usize::from(memory.take_passed(parent).is_some());
                    }
                }
                black_box(total);

                for idx in 0..256 {
                    let result = token_pool[idx + 256];
                    black_box(memory.remove_result(result));
                    while let Some(parent) = memory.release_next(result) {
                        black_box(parent);
                    }
                }

                for &token_id in token_pool.iter().take(256) {
                    memory.remove_parent(token_id);
                }

                black_box(memory.is_empty());
            },
            BatchSize::SmallInput,
        );
    });
}

/// Every basis spills. Its first tag is its unique maximum, so LEX and
/// MEA must agree with depth even though the rest of the tags are unsorted.
fn long_activations(tokens: &[TokenId]) -> Vec<Activation> {
    tokens
        .iter()
        .enumerate()
        .map(|(i, &token)| {
            let timestamp = Timestamp::new((i + 100) as u64);
            let mut recency = SmallVec::with_capacity(24);
            recency.push(RecencyTag::from_timestamp(timestamp).unwrap());
            for j in 1..24 {
                recency.push(if j % 5 == 0 {
                    RecencyTag::ABSENT
                } else {
                    RecencyTag::from_timestamp(Timestamp::new(((i + 7 * j) % 37) as u64)).unwrap()
                });
            }
            Activation {
                id: ActivationId::default(),
                rule: RuleId((i % 7) as u32),
                token,
                salience: Salience::DEFAULT,
                complexity: 0,
                timestamp,
                activation_seq: ActivationSeq::ZERO,
                recency,
            }
        })
        .collect()
}

fn queued(strategy: ConflictResolutionStrategy, input: Vec<Activation>) -> Agenda {
    let mut agenda = Agenda::with_strategy(strategy);
    for activation in input {
        agenda.add(activation);
    }
    agenda
}

fn cancel_quarter(agenda: &mut Agenda, tokens: &[TokenId]) -> usize {
    tokens
        .iter()
        .step_by(4)
        .map(|&token| agenda.remove_activations_for_token(token).len())
        .sum()
}

fn check_cancellations(strategy: ConflictResolutionStrategy, tokens: &[TokenId], focus_miss: bool) {
    let mut agenda = queued(strategy, long_activations(tokens));
    if focus_miss {
        assert!(!agenda.has_matching_rule(|_| false));
    }
    assert_eq!(cancel_quarter(&mut agenda, tokens), tokens.len() / 4);
    agenda.validate_consistency().unwrap();
    let mut expected: Vec<_> = tokens
        .iter()
        .enumerate()
        .filter_map(|(i, &token)| (i % 4 != 0).then_some(token))
        .collect();
    if strategy != ConflictResolutionStrategy::Breadth {
        expected.reverse();
    }
    for token in expected {
        assert_eq!(agenda.pop().unwrap().token, token);
    }
    assert!(agenda.pop().is_none());
    agenda.validate_consistency().unwrap();
}

fn bench_long_agenda(c: &mut Criterion) {
    let mut group = c.benchmark_group("agenda_long_basis");
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
        ConflictResolutionStrategy::Lex,
        ConflictResolutionStrategy::Mea,
    ] {
        let tokens = token_ids(1024);
        let input = long_activations(&tokens);
        group.bench_function(BenchmarkId::new("cycle", format!("{strategy:?}")), |b| {
            check_cancellations(strategy, &tokens, false);
            b.iter_batched(
                || input.clone(),
                |batch| {
                    let mut agenda = queued(strategy, batch);
                    black_box(cancel_quarter(&mut agenda, &tokens));
                    while let Some(activation) = agenda.pop() {
                        black_box(activation.id);
                    }
                },
                BatchSize::PerIteration,
            );
        });
        for n in [256, 1024] {
            let id = BenchmarkId::new(format!("cancel_{strategy:?}"), n);
            group.bench_function(id, |b| {
                check_cancellations(strategy, &tokens[..n], true);
                b.iter_batched_ref(
                    || {
                        let mut agenda = queued(strategy, input[..n].to_vec());
                        assert!(!agenda.has_matching_rule(|_| false));
                        agenda
                    },
                    |agenda| cancel_quarter(agenda, &tokens[..n]),
                    BatchSize::PerIteration,
                );
            });
        }
    }
    group.finish();
}

/// Hold the activation count constant while changing the number of priorities.
/// Empty recencies and equal complexity make all LEX and MEA ties oldest-first.
fn bench_salience(c: &mut Criterion) {
    let tokens = token_ids(1024);
    let mut group = c.benchmark_group("agenda_salience");
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
        ConflictResolutionStrategy::Lex,
        ConflictResolutionStrategy::Mea,
    ] {
        for levels in [1, 2, tokens.len()] {
            // An odd multiplier permutes each power-of-two range.
            let salience = |i: usize| (i * 1999 % levels) as i32 - (levels / 2) as i32;
            let input: Vec<_> = tokens
                .iter()
                .enumerate()
                .map(|(i, &token)| Activation {
                    id: ActivationId::default(),
                    rule: RuleId((i % levels) as u32),
                    token,
                    salience: Salience::new(salience(i)),
                    complexity: 0,
                    timestamp: Timestamp::new(i as u64),
                    activation_seq: ActivationSeq::ZERO,
                    recency: SmallVec::new(),
                })
                .collect();
            group.bench_function(BenchmarkId::new(format!("{strategy:?}"), levels), |b| {
                let mut oracle = queued(strategy, input.clone());
                assert_eq!(cancel_quarter(&mut oracle, &tokens), tokens.len() / 4);
                oracle.validate_consistency().unwrap();
                let mut expected: Vec<_> = (0..tokens.len()).filter(|i| i % 4 != 0).collect();
                if strategy == ConflictResolutionStrategy::Depth {
                    expected.reverse();
                }
                expected.sort_by_key(|&i| std::cmp::Reverse(salience(i)));
                for i in expected {
                    assert_eq!(oracle.pop().unwrap().token, tokens[i]);
                }
                assert!(oracle.pop().is_none());
                oracle.validate_consistency().unwrap();
                b.iter_batched(
                    || input.clone(),
                    |batch| {
                        let mut agenda = queued(strategy, batch);
                        black_box(cancel_quarter(&mut agenda, &tokens));
                        while let Some(activation) = agenda.pop() {
                            black_box(activation.id);
                        }
                    },
                    BatchSize::PerIteration,
                );
            });
        }
    }
    group.finish();
}

fn bench_agenda_token_index_cycle(c: &mut Criterion) {
    let token_pool = token_ids(128);

    c.bench_function("agenda_token_index_cycle", |b| {
        b.iter_batched(
            || {
                let mut temp: SlotMap<ActivationId, ()> = SlotMap::with_key();
                (Agenda::new(), temp.insert(()))
            },
            |(mut agenda, placeholder_id)| {
                for idx in 0..1024 {
                    let activation = Activation {
                        id: placeholder_id,
                        rule: RuleId((idx + 1) as u32),
                        token: token_pool[idx % token_pool.len()],
                        salience: Salience::new((idx % 8) as i32),
                        complexity: 0,
                        timestamp: Timestamp::new(idx as u64),
                        activation_seq: ActivationSeq::ZERO,
                        recency: SmallVec::new(),
                    };
                    black_box(agenda.add(activation));
                }

                let mut removed = 0usize;
                for &token_id in token_pool.iter().take(32) {
                    removed += agenda.remove_activations_for_token(token_id).len();
                }
                black_box(removed);

                while let Some(activation) = agenda.pop() {
                    black_box(activation.id);
                }
            },
            BatchSize::SmallInput,
        );
    });
}

/// Exercise cold membership allocations and the two/three-member boundary.
fn bench_beta_membership_sizes(c: &mut Criterion) {
    let mut group = c.benchmark_group("beta_membership_sizes");
    for size in [1, 2, 3, 32, 1024] {
        group.bench_function(size.to_string(), |b| {
            let ids = token_ids(size);
            let mut oracle = BetaMemory::new(BetaMemoryId(0));
            for &id in &ids {
                oracle.insert(id);
            }
            oracle.insert(ids[0]);
            assert_eq!(
                oracle.iter().collect::<Vec<_>>(),
                ids.iter().rev().copied().collect::<Vec<_>>()
            );
            oracle.remove(ids[0]);
            oracle.insert(ids[0]);
            let mut expected = ids[1..].to_vec();
            expected.push(ids[0]);
            expected.reverse();
            assert_eq!(oracle.iter().collect::<Vec<_>>(), expected);
            for &id in &ids {
                oracle.remove(id);
            }
            assert!(oracle.is_empty());
            b.iter(|| {
                let mut memory = BetaMemory::new(BetaMemoryId(0));
                for &id in &ids {
                    memory.insert(id);
                }
                black_box(memory.iter().count());
                for &id in &ids {
                    memory.remove(id);
                }
                black_box(memory);
            });
        });
    }
    group.finish();
}

fn bench_token_cascade_stack(c: &mut Criterion) {
    fn prepare(width: usize, depth: usize) -> (TokenStore, TokenId) {
        let mut store = TokenStore::new();
        let root = store.insert(Token {
            fact: None,
            values: BoundValues::new(),
            parent: None,
            owner_node: NodeId(0),
        });
        for _ in 0..width {
            let mut parent = root;
            for _ in 0..depth {
                parent = store.insert(Token {
                    fact: None,
                    values: BoundValues::new(),
                    parent: Some(parent),
                    owner_node: NodeId(1),
                });
            }
        }
        (store, root)
    }
    let mut group = c.benchmark_group("token_cascade_stack");
    for (name, width, depth) in [
        ("chain_32", 1, 32),
        ("fanout_4", 4, 1),
        ("fanout_32", 32, 1),
    ] {
        group.bench_function(name, |b| {
            let (mut oracle, root) = prepare(width, depth);
            let mut expected = Vec::new();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                stack.extend(oracle.children(id));
                expected.push(id);
            }
            let removed = oracle.remove_cascade(root);
            // remove_cascade promises membership, not the stack's sibling order.
            let mut actual: Vec<_> = removed.iter().map(|(id, _)| *id).collect();
            actual.sort_unstable();
            expected.sort_unstable();
            assert_eq!(actual, expected);
            assert_eq!(removed.len(), 1 + width * depth);
            assert!(oracle.is_empty());
            b.iter_batched_ref(
                || prepare(width, depth),
                |(store, root)| black_box(store.remove_cascade(*root)),
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_symbol_table_ascii_intern,
    bench_var_map_symbol_lookup_cycle,
    bench_compiler_bound_var_cycle,
    bench_compiler_validation_symbol_slot_cycle,
    bench_fact_membership,
    bench_fact_base_relation_index_cycle,
    bench_fact_base_relation_symbol_index_cycle,
    bench_fact_base_template_index_cycle,
    bench_token_parent_walk,
    bench_token_store_reverse_index_cycle,
    bench_token_fanout_delete,
    bench_token_cascade_stack,
    bench_alpha_network_reverse_index_cycle,
    bench_alpha_node_store_cycle,
    bench_alpha_memory_indexed_slots_cycle,
    bench_beta_fanout_index_cycle,
    bench_beta_memory_store_cycle,
    bench_beta_membership_sizes,
    bench_beta_match_memory_store_cycle,
    bench_beta_ncc_memory_store_cycle,
    bench_match_memory_outer_index_cycle,
    bench_ncc_memory_outer_index_cycle,
    bench_agenda_token_index_cycle,
    bench_long_agenda,
    bench_salience,
);
criterion_main!(benches);

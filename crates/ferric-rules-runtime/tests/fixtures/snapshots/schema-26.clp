; Saved after exactly one firing; eight positional matches remain pending.
; Seed expressions stay executable for subsequent resets after restoration.
(deftemplate bag (slot tag) (multislot left) (multislot right))
(defglobal ?*seen* = 0 ?*seed-number* = 7 ?*fixture-address* = FALSE)
(deffunction seed-fields () (create$ a b))
(deffacts seed
  (row (seed-fields))
  (seed-number (if FALSE then (assert (unused-effect 1)) else (+ ?*seed-number* 1)))
  (bag (tag (sym-cat sam ple)) (left (create$ a b)) (right (create$ c))))
(defrule row-split
  ?row <- (row $?left $?right)
  =>
  (bind ?*fixture-address* ?row)
  (bind ?*seen* (+ ?*seen* 1))
  (assert (row-widths (length$ $?left) (length$ $?right))))
(defrule bag-split
  ?bag <- (bag (tag ?tag) (left $?l1 $?l2) (right $?r1 $?r2))
  =>
  (bind ?*fixture-address* ?bag)
  (bind ?*seen* (+ ?*seen* 1))
  (assert (bag-widths (length$ $?l1) (length$ $?l2) (length$ $?r1) (length$ $?r2))))

; Dormant until after restore; y satisfies both alternatives but fires once.
(defrule field-alternative
  (choice ?value&~x|y)
  =>
  (assert (accepted ?value)))
(defrule sequence-alternative
  (choices $? ?value&~x|y $?)
  =>
  (assert (accepted-sequence ?value)))

; Persist both fixed-parameter queries and typed/query-restricted wildcards.
(defmethod fixture-method (?key $?rest) -1)
(defmethod fixture-method ((?key SYMBOL (eq ?key special))
                           ($?rest SYMBOL (> (length$ ?rest) 0)))
  (length$ ?rest))

; The first firing retains its supporting fact address in a global.

; Dormant expression effects must remain executable after restoration.
(deffunction fixture-mutate (?value) (assert (effect-created ?value)))
(defmethod fixture-effect-method ((?value INTEGER)) (assert (effect-method ?value)))
(defrule resume-effect
  (fixture-effect ?value)
  =>
  (bind ?made (fixture-mutate ?value))
  (printout t (fact-existp ?made) "|"
    (fact-existp (fixture-effect-method ?value)) "|"
    (do-for-fact ((?bag bag)) TRUE (length$ ?bag:left)) crlf)
  (retract ?made))

; Slot constraints and both default lifetimes survive restoration.
(defglobal ?*default-calls* = 0)
(deffunction fixture-weight () 3)
(deffunction fixture-next () (bind ?*default-calls* (+ ?*default-calls* 1)))
(deftemplate constrained
  (slot color (allowed-symbols red green))
  (slot weight (type INTEGER) (range 2 9) (default (fixture-weight)))
  (multislot labels (allowed-symbols label) (cardinality 2 3))
  (slot serial (type INTEGER) (default-dynamic (fixture-next))))
(deffacts constraint-seed (constrained))

; Builtin metadata keeps source value order and the partially consumed RNG.
(deftemplate fixture-enum (slot value (allowed-values z 7 "a" 2.5)))
(deffunction fixture-random () (random))
(deffacts random-seed (random-first (progn (seed 42) (random))))

; Retain primary blocker attachment histories, then migrate after restoration.
(deffacts blocker-seed
  (fixture-blocker a) (fixture-blocker b)
  (fixture-item 1) (fixture-item 2) (fixture-item 3)
  (fixture-other) (fixture-ncc-blocker a) (fixture-ncc-blocker b)
  (fixture-ncc-item 1) (fixture-ncc-item 2) (fixture-ncc-item 3))
(defrule fixture-negative-order
  (fixture-item ?x) (not (fixture-blocker ?))
  => (printout t "negative " ?x crlf))
(defrule fixture-ncc-order
  (fixture-ncc-item ?x)
  (not (and (fixture-ncc-blocker ?) (fixture-other)))
  => (printout t "ncc " ?x crlf))

; Definition-time salience and auto-focus survive restoration without reevaluation.
(defglobal ?*fixture-priority* = 12)
(defrule fixture-auto-focus
  (declare (salience ?*fixture-priority*) (auto-focus TRUE))
  (fixture-focus ?value)
  => (printout t "focus high " ?value crlf))
(defrule fixture-focus-low
  (fixture-focus ?value)
  => (printout t "focus low " ?value crlf))

; Dormant LEX/MEA specificity and absence positions survive restoration.
(defrule fixture-specific
  (fixture-order ?value&:(> ?value 0)&:(< ?value 100))
  (test (> ?value 1))
  => (printout t specific crlf))
(defrule fixture-general
  (fixture-order ?)
  => (printout t general crlf))
(defrule fixture-absent-first
  (not (fixture-order-block)) (fixture-order ?)
  => (printout t absent-first crlf))

; This test keeps an absence position of its own, as in CLIPS.
(defrule fixture-own-join
  (exists (not (fixture-order-block)) (test (> 1 0))) (test (> 2 0)) (fixture-order ?)
  => (printout t own-join crlf))

; Query restriction expressions and typed LHS conditionals remain executable.
(deftemplate fixture-query-record (slot value))
(deffacts fixture-query-seed
  (fixture-query-row 1) (fixture-query-row 2) (fixture-query-record (value 3)))
(defglobal ?*fixture-query-calls* = 0)
(deffunction fixture-query-targets ()
  (bind ?*fixture-query-calls* (+ ?*fixture-query-calls* 1))
  (create$ fixture-query-record fixture-query-row))
(deffunction fixture-query-count (?targets)
  (length$ (find-all-facts ((?f ?targets)) TRUE)))
(defrule fixture-query-resume
  (fixture-query-trigger)
  (test (if (any-factp ((?f fixture-query-record)) (= ?f:value 3))
          then TRUE else FALSE))
  => (printout t "query " (fixture-query-count (fixture-query-targets)) crlf))

; Native comparisons keep their function and the offset of each operand.
(defrule fixture-join-comparison
  (fixture-left ?x) (fixture-right ?y&:(> (- ?y 1) ?x)&:(<> ?y 9))
  => (printout t "join " ?x " " ?y crlf))
(defrule fixture-slot-comparison
  (fixture-pair ?x ?y&:(neq (+ ?x 1) ?y))
  => (printout t "pair " ?x " " ?y crlf))

; Patterns of one relation match a fact in the order of the pattern network.
(defrule fixture-pattern-exact
  (fixture-pattern 1 2) => (printout t "exact" crlf))
(defrule fixture-pattern-split
  (fixture-pattern $? ?x $?) => (printout t "split " ?x crlf))
(defrule fixture-pattern-positive
  (fixture-pattern ?x&:(> ?x 0) ?) => (printout t "positive" crlf))
(defrule fixture-pattern-later-split
  (fixture-pattern-ready) (fixture-pattern $? ?x $?)
  => (printout t "later split " ?x crlf))
(defrule fixture-pattern-later-exact
  (fixture-pattern-ready) (fixture-pattern 1 2) => (printout t "later exact" crlf))

; Never matches. Its pattern node keeps a query member, a template and a global.
(defrule fixture-pattern-query
  (fixture-pattern-ready)
  (fixture-pattern ?x&:(any-factp ((?f fixture-query-record))
                         (> ?f:value ?x ?*seed-number*)) $?)
  => (printout t "query pattern" crlf))

; Defglobal initializers remain executable: only a reset evaluates them again.
; The asserted marker is f-0, so the initial fact that follows it is f-1.
(deffunction fixture-start () 5)
(defglobal
  ?*fixture-tag* = (gensym*)
  ?*fixture-marker* = (assert (fixture-marker (fixture-start)))
  ?*fixture-markers* = (length$ (find-all-facts ((?f fixture-marker)) TRUE)))

; Methods dispatch in the order they were placed, not in index order.
(defmethod fixture-placed-method 2 ((?x INTEGER SYMBOL)) 2)
(defmethod fixture-placed-method 1 ((?x INTEGER FLOAT)) 1)

; Saved with matches of the first pattern, whose address the second one reads.
(deffacts fixture-address-seed (fixture-address-item 1) (fixture-address-item 2))
(defrule fixture-address-join
  ?item <- (fixture-address-item ?x) (fixture-address-holder ?item) (fixture-address-go)
  => (printout t "holds " ?x crlf))
(defrule fixture-address-absent
  ?item <- (fixture-address-item ?x) (not (fixture-address-holder ?item)) (fixture-address-go)
  => (printout t "lacks " ?x crlf))

; What the pattern network found is kept: a change of the limit counts for new
; facts only. The last two rules also keep the one match that decides.
(defglobal ?*fixture-limit* = 1)
(deffunction fixture-above (?value) (> ?value ?*fixture-limit*))
(deffacts fixture-walk-seed
  (fixture-walk 1 2 3) (fixture-limited 4) (fixture-limited 5) (fixture-walk-key 2))
(defrule fixture-walk-split
  (fixture-walk-ready) (fixture-walk $? ?x&:(fixture-above ?x) $?)
  => (printout t "above " ?x crlf))
(defrule fixture-walk-none
  (fixture-walk-key ?key) (not (fixture-limited ?x&:(> ?x ?key)))
  => (printout t "none above " ?key crlf))
(defrule fixture-walk-some
  (fixture-walk-key ?key) (exists (fixture-limited ?x) (test (fixture-above (- ?x ?key))))
  (fixture-walk-ready)
  => (printout t "some above " ?key crlf))

; UTF-8 text in a string and a symbol; schema-26-ascii.clp has the ASCII form.
(deffacts fixture-text-seed (fixture-text "saved \"café\"" saved-café))
(defrule fixture-text-join
  (fixture-text ?text ?symbol) (fixture-text-go ?text ?symbol)
  => (printout t "text " ?text " " ?symbol crlf))

; Rules share a join whatever they call its fields, and with it the test CE after
; it. Each result of a group holds the matches that agree with it. The rules that
; the test adds after the first firing see the older matches in other orders.
(deffacts fixture-share-seed
  (fixture-share 1 7) (fixture-share 2 8)
  (fixture-part a) (fixture-part b) (fixture-lid a) (fixture-lid b))
(defrule fixture-share-first
  (fixture-share ?x ?) (fixture-share-go ?tag) => (printout t "first " ?x " " ?tag crlf))
(defrule fixture-share-second
  (fixture-share ?n ?m) (test (> (+ ?m 0) ?n)) (fixture-share-go ?tag)
  => (printout t "second " ?n " " ?m " " ?tag crlf))
(defrule fixture-share-third
  (fixture-share ? ?m) (fixture-share-go ?tag) => (printout t "third " ?m " " ?tag crlf))
(defrule fixture-share-fourth
  (fixture-share ?a ?b) (test (> (+ ?b 0) ?a)) (fixture-share-go ?)
  => (printout t "fourth " ?a " " ?b crlf))
(defrule fixture-share-none
  (fixture-share ?x ?) (not (and (fixture-part ?p) (fixture-lid ?p))) (fixture-share-go ?)
  => (printout t "none " ?x crlf))
(defrule fixture-share-some
  (fixture-share ?x ?) (exists (fixture-part ?p) (fixture-lid ?p)) (fixture-share-go ?)
  => (printout t "some " ?x crlf))
(deffacts fixture-twice-seed (fixture-twice-go) (fixture-twice 1))
(defrule fixture-twice-one
  (not (and (fixture-twice-go) (fixture-twice ?))) => (printout t "one" crlf))
(defrule fixture-twice-two
  (not (and (fixture-twice-go) (fixture-twice ?) (fixture-twice ?))) => (printout t "two" crlf))
(defrule fixture-twice-supported
  (not (and (fixture-twice-go) (exists (fixture-twice ?)))) => (printout t "supported" crlf))

; A `not` and an `exists` keep the one match that decides about a partial match: the
; fact, which of its splits, and when it was found, on one list for both.
(deffunction fixture-same (?left ?right) (eq ?left ?right))
(deffacts fixture-decision-seed
  (fixture-chosen 2 3 1) (fixture-chosen 3 1 2) (fixture-fair)
  (fixture-wish 1) (fixture-wish 2) (fixture-wish 3))
(defrule fixture-wish-denied
  (fixture-wish ?x) (not (fixture-chosen $? ?y&:(fixture-same ?x ?y) $?))
  => (printout t "denied " ?x crlf))
(defrule fixture-wish-lost
  (fixture-wish ?x) (not (and (fixture-fair) (exists (fixture-chosen $? ?x $?))))
  => (printout t "lost " ?x crlf))

; Two modules have a relation `fixture-own`, and a third imports that of the first. Their
; rules have the same conditions, but each asks for the facts that its module sees.
(defmodule FIXTURE-OWNER (export deftemplate fixture-tick fixture-own))
(deffacts FIXTURE-OWNER::seed (fixture-own 5))
(defrule FIXTURE-OWNER::see (declare (auto-focus TRUE))
  (fixture-tick ?n) (fixture-own ?x)
  (test (any-factp ((?own fixture-own)) (> (nth$ 1 ?own:implied) ?n)))
  => (printout t "owner " ?n " " ?x crlf))
(defmodule FIXTURE-IMPORTER (import FIXTURE-OWNER deftemplate ?ALL))
(defrule FIXTURE-IMPORTER::see (declare (auto-focus TRUE))
  (fixture-tick ?n) (fixture-own ?x)
  (test (any-factp ((?own fixture-own)) (> (nth$ 1 ?own:implied) ?n)))
  => (printout t "importer " ?n " " ?x crlf))
(defmodule FIXTURE-OTHER (import FIXTURE-OWNER deftemplate fixture-tick))
(deffacts FIXTURE-OTHER::seed (fixture-own 1))
(defrule FIXTURE-OTHER::see (declare (auto-focus TRUE))
  (fixture-tick ?n) (fixture-own ?x)
  (test (any-factp ((?own fixture-own)) (> (nth$ 1 ?own:implied) ?n)))
  => (printout t "other " ?n " " ?x crlf))

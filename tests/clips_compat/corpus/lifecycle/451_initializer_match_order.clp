; Facts from initializers match rules that start with a pattern at once. Rules
; that need no fact match after the initializers and before the deffacts.
(defglobal ?*f* = (progn (assert (a 1)) (assert (b 1)) (retract (assert (a 2))) done))
(deffacts d (b 2))
(defrule empty => (printout t "empty" crlf))
(defrule positive (a ?x) => (printout t "positive" crlf))
(defrule test-first (test (eq ?*f* done)) (a ?x) => (printout t "test-first" crlf))
(defrule negated (not (c ?x)) => (printout t "negated" crlf))
(defrule universal (forall (a ?x) (b ?x)) => (printout t "universal" crlf))
(defrule existential (exists (a ?x)) => (printout t "existential" crlf))
(defrule conjunction (exists (a ?x) (b ?x)) => (printout t "conjunction" crlf))
(defrule negated-first (not (c ?x)) (b ?y) => (printout t "negated-first " ?y crlf))
(defrule initial (initial-fact) => (printout t "initial" crlf))

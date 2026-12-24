;; `test` CEs that read pattern addresses.
(deftemplate item (slot n))
(deffacts d (item (n 1)) (item (n 2)) (holds nothing))
(defrule differ (declare (salience 9)) ?a <- (item (n 1)) ?b <- (item (n 2)) (test (neq ?a ?b)) => (printout t "differ" crlf))
(defrule same (declare (salience 8)) ?a <- (item (n ?x)) ?b <- (item (n ?y)) (test (eq ?a ?b)) => (assert (same ?x ?y)))
(defrule show (declare (salience 7)) (same 1 1) (same 2 2) (not (same 1 2)) => (printout t "same" crlf))
(defrule hold (declare (salience 6)) ?a <- (item (n 1)) ?h <- (holds nothing) => (retract ?h) (assert (holds ?a)) (printout t "holds 1" crlf))
(defrule held ?a <- (item (n ?n)) (holds ?r) (test (eq ?r ?a)) => (printout t "held " ?n crlf))
(defrule loose (declare (salience -1)) ?a <- (item (n ?n)) (not (and (holds ?r) (test (eq ?r ?a)))) => (printout t "loose " ?n crlf))

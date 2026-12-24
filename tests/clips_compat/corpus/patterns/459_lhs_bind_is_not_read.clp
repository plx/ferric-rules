; A `bind` in a rule condition has a value, but the variables that the condition
; reads are the matched ones, so no later read sees it. Callables called from a
; condition have ordinary locals.
(deffunction next (?n) (bind ?n (+ ?n 1)) ?n)
(deffunction record (?v) (assert (later ?v)))
(deffacts d (n 3) (list a b))
(defrule start (declare (salience 20)) => (record 1))
(defrule t1 (declare (salience 10)) (n ?x) (test (progn (bind ?x 9) (= ?x 9))) => (printout t "unexpected t1" crlf))
(defrule t2 (declare (salience 9)) (n ?x) (test (progn (bind ?x 9) (= ?x 3))) => (printout t "matched value " ?x crlf))
(defrule t3 (declare (salience 8)) (n ?x) (test (= (bind ?x (+ ?x 6)) 9)) => (printout t "bind value " ?x crlf))
(defrule t4 (declare (salience 7)) (n ?x) (test (progn (bind ?x) (= ?x 3))) => (printout t "unbind " ?x crlf))
(defrule t5 (declare (salience 6)) (list $?y) (test (progn (bind ?y 1 2 3) (= (length$ ?y) 2))) => (printout t "multifield " ?y crlf))
(defrule t6 (declare (salience 5)) (n ?x&:(progn (bind ?x 5) (= ?x 3))) => (printout t "predicate " ?x crlf))
(defrule t7 (declare (salience 4)) (n ?x) (list $? =(progn (bind ?x 0) (if (= ?x 3) then b else z))) => (printout t "return value " ?x crlf))
(defrule t8 (declare (salience 3)) (not (and (n ?x) (test (progn (bind ?x 9) (= ?x 9))))) => (printout t "negated" crlf))
(defrule t9 (declare (salience 2)) (n ?x) (test (= (next ?x) 4)) => (printout t "callable " ?x crlf))
(defrule t10 (declare (salience 1)) (later ?v) (test (progn (bind ?v 5) (= ?v 1))) => (printout t "asserted by a callable " ?v crlf))

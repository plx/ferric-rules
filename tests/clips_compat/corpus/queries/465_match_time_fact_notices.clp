; Fact functions called while matching print the same notices as in actions.
(defrule start => (assert (n 98)) (printout t "asserted" crlf) (assert (n 1) (n -1)))
(defrule by-test (declare (salience 2)) (n ?x) (test (fact-slot-names ?x)) => (printout t "test " ?x crlf))
(defrule by-constraint (declare (salience 1))
  (n ?x&:(neq FALSE (fact-slot-value ?x implied))) => (printout t "constraint " ?x crlf))
(defrule by-call (declare (salience -1)) =>
  (loop-for-count (?i 70 71) do (retract ?i))
  (printout t "done" crlf))

; MAIN does not see the deftemplate, so that t is an ordered relation there.
(defmodule A)
(deftemplate A::t (slot v))
(deffacts A::start (t (v 1)))
(defrule A::use (t (v ?v)) => (printout t "A " ?v crlf))
(deffacts MAIN::start (t 2))
(deffunction MAIN::add (?x) (assert (t ?x ?x)))
(defrule MAIN::act
  =>
  (printout t (fact-relation (add 3)) crlf)
  (printout t (fact-slot-value (assert-string "(t 4)") implied) crlf)
  (printout t (fact-slot-value (eval "(assert (t))") implied) crlf)
  (do-for-all-facts ((?f t)) TRUE (printout t (fact-slot-value ?f implied) " "))
  (printout t crlf)
  (focus A))
(defrule MAIN::see (declare (salience -1)) (t $?all) => (printout t "MAIN " ?all crlf))

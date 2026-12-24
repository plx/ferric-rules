;; Without a shared variable, `exists` over `or` follows the logic, next to the 484_gap cases.
(deffacts d (a 2) (p 1) (p 2))
(defrule r (p ?x) (exists (a 2) (or (b 2) (c 2))) => (printout t "r " ?x crlf))
(defrule add (declare (salience -5)) => (printout t "add" crlf) (assert (c 2)))
(defrule z (declare (salience -10)) => (printout t "end" crlf))

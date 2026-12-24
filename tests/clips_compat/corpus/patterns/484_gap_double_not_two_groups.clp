;; An explicit double negation with two nested groups that share `?x`, which holds for `?x` = 2 only.
(deffacts d (a 2) (c 2) (p 1) (p 2))
(defrule r (p ?x) (not (and (not (and (a ?x) (b ?x))) (not (and (a ?x) (c ?x))))) => (printout t "r " ?x crlf))
(defrule z (declare (salience -10)) (p 1) => (printout t "end" crlf))

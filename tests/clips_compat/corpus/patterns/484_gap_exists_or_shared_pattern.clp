;; Only `?x` = 2 has (a ?x) with (b ?x) or (c ?x). The `or` makes two nested groups that share `?x`.
(deffacts d (a 2) (c 2) (p 1) (p 2))
(defrule r (p ?x) (exists (a ?x) (or (b ?x) (c ?x))) => (printout t "r " ?x crlf))
(defrule z (declare (salience -10)) (p 1) => (printout t "end" crlf))

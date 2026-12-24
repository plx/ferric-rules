;; Only `?x` = 1 has (c ?x) without (a ?x). The `or` makes two nested groups that share `?x`.
(deffacts d (p 1) (p 2) (c 1))
(defrule r (p ?x) (exists (not (a ?x)) (or (b ?x) (c ?x))) => (printout t "r " ?x crlf))
(defrule z (declare (salience -10)) (p 1) => (printout t "end" crlf))

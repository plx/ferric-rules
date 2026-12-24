;; Only `?x` = 2 has (b ?x) or (c ?x). The `or` makes two nested groups that share `?x`.
(deffacts d (c 2) (p 1) (p 2))
(defrule r (p ?x) (exists (test (> ?x 0)) (or (b ?x) (c ?x))) => (printout t "r " ?x crlf))
(defrule z (declare (salience -10)) (p 1) => (printout t "end" crlf))

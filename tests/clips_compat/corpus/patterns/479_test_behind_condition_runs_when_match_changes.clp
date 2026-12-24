; A test CE behind a `not` or `exists` belongs to its join, which evaluates it
; again before a new fact blocks a match that has passed.
(deffunction called (?rule ?x) (printout t "[" ?rule " " ?x "]") TRUE)
(defrule a (p ?x) (not (b ?x)) (test (called a ?x)) => (printout t "a " ?x crlf))
(defrule b (p ?x) (not (b ?y&:(> ?y ?x))) (test (called b ?x)) => (printout t "b " ?x crlf))
(defrule c (p ?x) (not (and (b ?x) (c ?x))) (test (called c ?x)) => (printout t "c " ?x crlf))
(defrule e (p ?x) (exists (b ?x) (c ?x)) (test (called e ?x)) => (printout t "e " ?x crlf))
(defrule f (p ?x) (exists (b ?x)) (test (called f ?x)) => (printout t "f " ?x crlf))

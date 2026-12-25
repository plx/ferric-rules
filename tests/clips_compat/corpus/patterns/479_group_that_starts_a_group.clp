; A group whose first condition is a group too: what the rest of the outer one reads of
; earlier patterns, CLIPS compares for the inner one as well.
(defglobal ?*limit* = 1)
(defrule late (a ?x) (exists (exists (t ?) (c ?)) (b ?x)) => (printout t "late " ?x crlf))
(defrule test (d ?x) (not (and (exists (e ?) (f ?)) (test (> ?x ?*limit*)))) => (printout t "test " ?x crlf))
(defrule alone (g ?x) (not (and (h ?) (i ?))) => (printout t "alone " ?x crlf))
(defrule inner (g ?x) (exists (not (and (h ?) (i ?))) (j ?x)) => (printout t "inner " ?x crlf))
(defrule third (k ?x ?y) (not (and (not (and (not (and (l ?) (m ?))) (n ?y))) (o ?x)))
  => (printout t "third " ?x ?y crlf))
(deffacts start (a 1) (a 2) (b 1) (b 2) (t 1) (c 1))

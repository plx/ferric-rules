;; `(not (exists P))` and `(exists (exists P))` with a general predicate in P.
(defrule e (go) (not (exists (foo ?x&:(> (* ?x ?x) 4)))) => (printout t "not-exists" crlf))
(defrule f (go) (exists (exists (foo ?x&:(> (* ?x ?x) 4)))) => (printout t "exists-exists" crlf))
(defrule g (go) (not (foo ?x&:(> (* ?x ?x) 4))) => (printout t "direct-not" crlf))
(deffacts d (go) (foo 1))

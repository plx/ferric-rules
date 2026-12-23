;; Return-value constraints and predicates over an outer variable inside `exists`.
(deftemplate item (slot a) (slot b))
(defrule e (exists (item (a ?x) (b =(* ?x ?x)))) => (printout t "exists on" crlf))
(defrule k (k ?k) (exists (item (a ?x&:(> (* ?x ?x) ?k)))) => (printout t "exists k " ?k crlf))
(defrule k2 (k ?k) (not (not (item (a ?x&:(> (* ?x ?x) ?k))))) => (printout t "notnot k " ?k crlf))
(defrule k3 (k ?k) (exists (item (a =(* ?k ?k)))) => (printout t "exists ret " ?k crlf))
(deffacts d (item (a 3) (b 8)) (item (a 2) (b 4)) (k 1) (k 5) (k 100))

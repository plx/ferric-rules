; An error in a join test blocks a negated condition, but it is no match for a
; positive or existential one.
(defrule positive (k ?k) (item ?x&:(> ?x ?k)) => (printout t "positive" crlf))
(defrule none (k ?k) (not (item ?x&:(> ?x ?k))) => (printout t "none" crlf))
(defrule none-tested (k ?k) (not (and (item ?x) (test (>= ?x ?k)))) =>
  (printout t "none tested" crlf))
(defrule none-paired (k ?k) (not (and (item ?x) (k ?y) (test (> ?x ?y)))) =>
  (printout t "none paired" crlf))
(defrule all (k ?k) (forall (item ?x) (test (> ?x ?k))) => (printout t "all" crlf))
(defrule some (k ?k) (exists (item ?x&:(> ?x ?k))) => (printout t "some" crlf))
(defrule local (k ?k) (not (item ?x&:(> ?x 0))) => (printout t "local" crlf))

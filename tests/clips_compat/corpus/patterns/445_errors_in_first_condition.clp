; An error in the first condition of a rule does not block it, unlike in a later
; one.
(defrule none (not (and (item ?x) (test (> ?x 0)))) => (printout t "none" crlf))
(defrule all (forall (item ?x) (test (> ?x 0))) => (printout t "all" crlf))
(defrule some (exists (item ?x) (test (> ?x 0))) => (printout t "some" crlf))
(defrule later (k) (not (and (item ?x) (test (> ?x 0)))) => (printout t "later" crlf))
(deffacts d (k) (item b))

; When the fact that decided goes away, the next one decides. There an error
; counts as a match for every kind of condition, but only on a later fact.
(defrule none (k ?k) (not (item ?x&:(> ?x ?k))) => (printout t "none" crlf))
(defrule some (k ?k) (exists (item ?x&:(> ?x ?k))) (go) => (printout t "some" crlf))
(defrule first (exists (item ?x) (test (> ?x 0))) (go) => (printout t "first" crlf))

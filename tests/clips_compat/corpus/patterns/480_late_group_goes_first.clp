; The join of a rule that is added later copies the partial matches that are there then, so
; these copies are the last ones and go first. If the rules were there before the facts,
; it is the other way round.
(defrule early (go) (not (and (a ?) (b ?))) => (printout t "early" crlf))
(defrule pair (x) (a ?) (c ?) => (printout t "pair" crlf))
(defrule known (k ?x) (not (and (e ?x) (f ?w) (test (= ?w 1)) (z))) => (printout t "known " ?x crlf))
(deffacts d (go) (a 1) (b 1) (c 1) (x) (k 1) (k 2) (e 1) (e 2) (f 1) (f 2))

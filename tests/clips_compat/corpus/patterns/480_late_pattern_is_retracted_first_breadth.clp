; A fact has found the matches of late patterns last, so retracting it settles
; them before those of the other rules.
(defrule start (declare (salience 20)) (go) =>
  (set-strategy breadth)
  (build "(defrule late (c ?x) (not (and (a ?x&~1) (b ?x))) => (printout t \"late \" ?x crlf))"))
(defrule zap (declare (salience 10)) ?f <- (a 2) => (retract ?f))
(defrule old (c ?) (not (and (a ?x&~1) (c ?x))) (b ?x) => (printout t "old " ?x crlf))
(deffacts d (go) (a 1) (b 1) (c 2) (c 1) (a 2) (b 2))

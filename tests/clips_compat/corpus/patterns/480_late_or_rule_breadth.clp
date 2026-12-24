; The variants of a rule with `or` are primed together, and each fact then goes
; through the new patterns of all of them.
(defrule start (declare (salience 10)) (go) =>
  (set-strategy breadth)
  (build "(defrule late (r ?x) (or (s ?y) (t ?y) (and (u) (s ?y))) => (printout t \"late \" ?x ?y crlf))"))
(defrule old (r ?x) => (printout t "old " ?x crlf))
(deffacts d (go) (s 1) (r 1) (t 2) (u) (r 2) (s 3))

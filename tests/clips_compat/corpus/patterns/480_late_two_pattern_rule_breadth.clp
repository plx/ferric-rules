; The late rule sees the matches of a shared join oldest first, and then the facts
; go through its own pattern one by one.
(defrule start (declare (salience 10)) (go) =>
  (set-strategy breadth)
  (build "(defrule o2 (r ?x) (s ?y) => (printout t \"o2 \" ?x ?y crlf))"))
(defrule o1 (r ?x) => (printout t "o1 " ?x crlf))
(deffacts d (go) (r 1) (r 2) (s 1) (s 2))

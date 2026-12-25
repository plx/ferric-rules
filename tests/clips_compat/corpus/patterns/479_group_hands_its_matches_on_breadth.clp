; When the first result of a group goes, the next one takes over all matches that
; it held, the last one first. New matches come before them.
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule none (a ?x) (not (and (b ?) (c))) => (printout t "none " ?x crlf))
(defrule some (a ?x) (exists (b ?) (c)) => (printout t "some " ?x crlf))
(defrule go (declare (salience 5)) (go) ?b1 <- (b 1) ?a2 <- (a 2) =>
  (bind ?b2 (assert (b 2)))
  (assert (a 3))
  (bind ?b3 (assert (b 3)))
  (retract ?b1)
  (assert (a 4))
  (retract ?a2)
  (retract ?b2)
  (assert (a 5))
  (assert (last ?b3)))
(defrule last (declare (salience -5)) (last ?b) =>
  (printout t "last" crlf)
  (retract ?b))
(defrule again (declare (salience -10)) (last ?) =>
  (printout t "again" crlf)
  (assert (b 4)))
(deffacts d (c) (b 1) (a 1) (a 2) (go))

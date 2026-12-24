; The test CE after a negation belongs to it. A match that it has kept back is
; still blocked by a new fact once the test holds, and takes its turn among the
; matches that this fact blocks. If the test does not hold, the fact blocks none,
; and it does not count either when a later one that blocks them goes.
(defglobal ?*limit* = 0)
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule r (a ?x) (not (b ?)) (test (< ?x ?*limit*)) => (printout t "r " ?x crlf))
(defrule go (declare (salience 5)) (go) =>
  (bind ?*limit* 3)
  (assert (a 1.5))
  (bind ?*limit* 10)
  (bind ?first (assert (b 1)))
  (assert (a 4))
  (retract ?first)
  (assert (next)))
(defrule next (declare (salience -5)) (next) =>
  (bind ?*limit* 2)
  (bind ?second (assert (b 2)))
  (assert (a 0))
  (bind ?*limit* 10)
  (bind ?third (assert (b 3)))
  (retract ?third)
  (printout t "third is gone" crlf)
  (assert (last ?second)))
(defrule last (declare (salience -10)) (last ?second) =>
  (retract ?second)
  (printout t "second is gone" crlf))
(deffacts d (a 1) (a 2) (a 3) (go))

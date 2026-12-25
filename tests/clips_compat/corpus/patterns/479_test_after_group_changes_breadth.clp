; The test CE after a group belongs to it. A result that arrives while the test
; does not hold leaves a match as it is, and a later result can block the match
; instead. If that one goes, the older result does not count any more.
(defglobal ?*on* = TRUE)
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule none (a ?x) (not (and (d ?) (e))) (test (eq ?*on* TRUE)) => (printout t "none " ?x crlf))
(defrule some (a ?x) (exists (d ?) (e)) (test (eq ?*on* TRUE)) => (printout t "some " ?x crlf))
(defrule go (declare (salience -5)) (go) =>
  (bind ?*on* FALSE)
  (assert (a 2))
  (bind ?first (assert (d 1)))
  (assert (a 3))
  (printout t "off" crlf)
  (assert (next ?first)))
(defrule next (declare (salience -10)) (next ?first) =>
  (bind ?*on* TRUE)
  (bind ?second (assert (d 2)))
  (printout t "on" crlf)
  (assert (last ?first ?second)))
(defrule last (declare (salience -15)) (last ?first ?second) =>
  (retract ?second)
  (printout t "second is gone" crlf)
  (assert (end ?first)))
(defrule end (declare (salience -20)) (end ?first) =>
  (assert (a 4))
  (retract ?first)
  (printout t "first is gone" crlf))
(deffacts d (e) (a 1) (go))

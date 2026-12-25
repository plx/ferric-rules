; A late rule goes on to visit the matches that it found oldest first, after those
; that came later. The next late rule takes over that order in reverse.
(deffunction tell (?rule ?x ?y) (printout t ?rule " " ?x ?y crlf))
(defrule start (declare (salience 10)) ?go <- (go 1) =>
  (retract ?go)
  (set-strategy breadth)
  (build "(defrule second (r ?x) (s ?y) => (tell second ?x ?y))")
  (assert (r 3) (s 1) (go 2)))
(defrule again (declare (salience 10)) ?go <- (go 2) =>
  (retract ?go)
  (build "(defrule third (r ?x) (t ?y) => (tell third ?x ?y))")
  (assert (r 4) (s 2) (t 1)))
(defrule first (r ?x) => (printout t "first " ?x crlf))
(deffacts d (go 1) (r 1) (r 2))

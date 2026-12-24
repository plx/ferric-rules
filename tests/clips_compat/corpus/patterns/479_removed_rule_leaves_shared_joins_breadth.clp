; Joins and their tests stay as long as a rule uses them, with the matches in them
; and in their old place. The rule that they were made for can go.
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule a1 (a ?x ?) (test (> (+ ?x 0) 1)) (go ?n) => (printout t "a1 " ?x ?n crlf))
(defrule b1 (a ?x ?) (not (and (b ?x ?z) (c ?z))) (test (< ?x 9)) (go ?n) => (printout t "b1 " ?x ?n crlf))
(defrule c1 (a ? ?w) (exists (b ?w ?z) (c ?z)) => (printout t "c1 " ?w crlf))
(defrule a2 (a ?p ?q) (test (> (+ ?p 0) 1)) (go ?n) => (printout t "a2 " ?p ?q ?n crlf))
(defrule b2 (a ?p ?q) (not (and (b ?p ?r) (c ?r))) (test (< ?p 9)) (go ?) => (printout t "b2 " ?p ?q crlf))
(defrule c2 (a ?o ?w) (exists (b ?w ?z) (c ?z)) => (printout t "c2 " ?o ?w crlf))
(defrule a0 (a ?p ?q) => (printout t "a0 " ?p ?q crlf))
(defrule remove (declare (salience 5)) ?go <- (remove) =>
  (retract ?go)
  (undefrule a1) (undefrule b1) (undefrule c1)
  (assert (a 3 1) (c 7) (go 2))
  (build "(defrule a1 (a ?x ?) (test (> (+ ?x 0) 1)) => (printout t \"new a1 \" ?x crlf))")
  (assert (a 4 2) (b 2 7)))
(deffacts d (a 1 2) (a 2 1) (b 1 7) (remove) (go 1))

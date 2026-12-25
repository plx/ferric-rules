; CLIPS has one test for a predicate constraint and a test CE, and for `and` and
; several test CEs. Other ways to write a test make a join of their own.
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule constraint (a ?x) (b ?y&:(> ?y ?x)) => (printout t "constraint " ?x ?y crlf))
(defrule swapped (a ?x) (b ?y&:(< ?x ?y)) => (printout t "swapped " ?x ?y crlf))
(defrule test-ce (a ?n) (b ?m) (test (> ?m ?n)) => (printout t "test-ce " ?n ?m crlf))
(defrule both (a ?x) (b ?y) (test (> ?y ?x)) (test (<> ?y 4)) => (printout t "both " ?x ?y crlf))
(defrule differs (a ?x) (b ?y&~?x) => (printout t "differs " ?x ?y crlf))
(defrule conjunction (a ?x) (b ?y) (test (and (> ?y ?x) (<> ?y 4)))
  => (printout t "conjunction " ?x ?y crlf))
(defrule neq (a ?x) (b ?y&:(neq ?y ?x)) => (printout t "neq " ?x ?y crlf))
(defrule unnamed (a ?x) (b ~?x) => (printout t "unnamed " ?x crlf))
(deffacts f (a 1) (a 2) (b 3) (b 4))

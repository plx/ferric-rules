; A test CE belongs to the join of the pattern before it, so rules share the join
; only if they have the same tests.
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule r1 (a ?x) => (printout t "r1" crlf))
(defrule r2 (a ?x) (test (> ?x 0)) => (printout t "r2" crlf))
(defrule r3 (a ?y) => (printout t "r3" crlf))
(defrule r4 (a ?y) (test (> ?y 0)) => (printout t "r4" crlf))
(defrule r5 (a ?y) (test (> ?y 1)) => (printout t "r5" crlf))
(defrule r6 (a ?x) (b ?x) (test (> ?x 1)) => (printout t "r6" crlf))
(defrule r7 (a ?x) (b ?x) => (printout t "r7" crlf))
(defrule r8 (a ?x) (b ?x) (test (> ?x 1)) => (printout t "r8" crlf))
(deffacts f (a 5) (b 5) (a 6) (b 6))

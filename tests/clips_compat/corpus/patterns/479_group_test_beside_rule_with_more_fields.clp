; The second rule of each pair makes the join that both share inside a group bind one
; more field. The test of the first rule there still reads the address ?f of the fact
; before the group, so `a` does not fire.
(deffunction show (?rule ?f) (printout t ?rule " tests fact " (fact-index ?f) crlf) TRUE)
(defrule a ?f <- (p1 ?id) (not (and (q1 ?i ?) (stock ?n) (test (= (fact-index ?f) ?n))))
  => (printout t "a " ?id crlf))
(defrule a2 (p1 ?id) (not (and (q1 ?i ?price) (cheap ?price))) => (printout t "a2 " ?id crlf))
(defrule b ?f <- (p2 ?id) (exists (q2 ?i ?) (stock ?n&:(show b ?f))) => (printout t "b " ?id crlf))
(defrule b2 (p2 ?id) (q2 ?i ?price) (cheap ?price) => (printout t "b2 " ?id crlf))
(defrule c ?f <- (p3 ?id) (not (and (q3 ?i ?) (not (and (stock ?n) (test (show c ?f))))))
  => (printout t "c " ?id crlf))
(defrule c2 (p3 ?id) (exists (q3 ?i ?price) (cheap ?price)) => (printout t "c2 " ?id crlf))
(defrule d ?f <- (p4 ?id) (not (and (q4 ?i ?) (not (cheap ?i)) (test (show d ?f))))
  => (printout t "d " ?id crlf))
(defrule d2 (p4 ?id) (not (and (q4 ?i ?price) (cheap ?price))) => (printout t "d2 " ?id crlf))
(defrule e ?f <- (p5 ?id) (not (and (q5 ?i ?) (test (show e ?f)))) => (printout t "e " ?id crlf))
(defrule e2 (p5 ?id) (not (and (q5 ?i ?price) (test (> ?price 99)))) => (printout t "e2 " ?id crlf))
(defrule e3 (p5 ?id) (not (and (q5 ?i ?price) (cheap ?price))) => (printout t "e3 " ?id crlf))
(defrule start (declare (salience 10)) =>
  (assert (p1 7) (p2 7) (p3 7) (p4 7) (p5 7) (stock 1)
    (q1 2 99) (q2 2 99) (q3 2 99) (q4 2 99) (q5 2 99)))

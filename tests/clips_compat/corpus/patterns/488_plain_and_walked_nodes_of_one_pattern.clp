; A pattern with a multifield goes to a join and to conditions that keep every
; match for a test CE. A new match enters all of them once, the newest first.
(defrule once (b ?x) (exists (l ?x $?) (test (numberp ?x))) (l ?x $?) => (printout t "once " ?x crlf))
(defrule older (exists (m $? ?x $?) (test (numberp 1))) => (printout t "older" crlf))
(defrule each (m $? ?x $?) => (printout t "each " ?x crlf))
(defrule newer (exists (m $? ?x $?) (test (numberp 2))) => (printout t "newer" crlf))
(defrule none (not (n ?x $?)) (test (numberp 1)) => (printout t "none" crlf))
(defrule one (n ?x $?) => (printout t "one " ?x crlf))
(defrule some (exists (n ?x $?) (test (numberp ?x))) => (printout t "some" crlf))
(defrule two (n ?x $?) (n ?y $?) => (printout t "two " ?x ?y crlf))
(defrule go (declare (salience -5)) (go ?step) =>
  (switch ?step
    (case 1 then (assert (l 2)) (assert (m 1 2)))
    (case 2 then (bind ?n (assert (n 1 2))) (assert (n 3)) (assert (go 3)))
    (case 3 then (assert (l 2 2)) (do-for-all-facts ((?n n)) TRUE (retract ?n)))))
(deffacts d (b 2) (go 2) (go 1))

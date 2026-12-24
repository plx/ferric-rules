; The splits that pass are kept, longest leading capture first, and later partial
; matches join them without another evaluation.
(deffunction check (?x) (printout t "check " ?x crlf) (> ?x 1))
(defrule split (go ?n) (b $?a ?x&:(check ?x) $?c) =>
  (printout t "split " ?n " " ?x " " ?a ?c crlf))
(defrule some (go ?n) (exists (b $? ?x&:(check ?x) $?)) => (printout t "some " ?n crlf))
(defrule none (go ?n) (not (b $? ?x&:(check ?x) $?)) => (printout t "none " ?n crlf))
(deffacts d (go 1) (b 1 3 2) (go 2))
(defrule replace (declare (salience -5)) ?b <- (b 1 $?) => (retract ?b) (assert (b 0 1)))
(defrule z (declare (salience -10)) => (printout t "done" crlf))

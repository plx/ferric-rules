;; An empty deffunction or a defgeneric declares a function, so that two can call each
;; other.
;; Level: interaction
;; Covers: deffunction, defgeneric, defmethod, recursion, forward-reference, source-order
(deffunction is-odd (?n))
(deffunction is-even (?n) (if (= ?n 0) then TRUE else (is-odd (- ?n 1))))
(deffunction is-odd (?n) (if (= ?n 0) then FALSE else (is-even (- ?n 1))))
(defgeneric size)
(deffunction total (?a ?b) (+ (size ?a) (size ?b)))
(defmethod size ((?x INTEGER)) ?x)
(defmethod size ((?x SYMBOL)) (total 1 2))
(defrule show =>
  (printout t (is-even 4) " " (is-even 3) " " (is-odd 3) crlf)
  (printout t (total 4 a) crlf))

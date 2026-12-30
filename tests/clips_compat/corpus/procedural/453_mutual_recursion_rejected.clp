;; A function can call itself, but the first of two that call each other is rejected
;; unless the second is declared before it.
;; Level: interaction
;; Covers: deffunction, recursion, unknown-call, source-order, compile-time-validation
(deffunction countdown (?n) (if (= ?n 0) then done else (countdown (- ?n 1))))
(deffunction is-even (?n) (if (= ?n 0) then TRUE else (is-odd (- ?n 1))))
(deffunction is-odd (?n) (if (= ?n 0) then FALSE else (is-even (- ?n 1))))
(defrule show => (printout t (countdown 3) crlf))

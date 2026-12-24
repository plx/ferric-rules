(defrule bad => (printout t (+ 1 (str-cat "a" "b")) crlf))
(defrule later => (printout t "later" crlf))

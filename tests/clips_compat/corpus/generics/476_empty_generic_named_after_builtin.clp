; A defgeneric may take the name of an overloadable system function. Without
; methods, calls still run the system function.
(defgeneric str-cat)
(defgeneric +)
(defrule r => (printout t (str-cat a 1) " " (+ 1 2) crlf))
